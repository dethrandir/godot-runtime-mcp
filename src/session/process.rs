use std::time::Duration;

use crate::error::Result;

#[derive(Debug)]
pub struct ManagedChild {
    child: tokio::process::Child,
    #[cfg(unix)]
    pgid: Option<i32>,
    reaped: bool,
}

impl ManagedChild {
    /// Spawns `cmd` in its own session/process group so the entire process tree
    /// can be terminated cleanly by `-pgid`.
    pub fn spawn_isolated(mut cmd: tokio::process::Command) -> Result<Self> {
        #[cfg(unix)]
        {
            // Safety: pre_exec runs in the forked child prior to execve.
            // Only async-signal-safe syscalls (setsid, prctl) are invoked.
            unsafe {
                cmd.pre_exec(|| {
                    if libc::setsid() == -1 {
                        return Err(std::io::Error::last_os_error());
                    }
                    #[cfg(target_os = "linux")]
                    {
                        if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM) == -1 {
                            return Err(std::io::Error::last_os_error());
                        }
                    }
                    Ok(())
                });
            }
        }

        let child = cmd.spawn()?;
        #[cfg(unix)]
        let pgid = child.id().map(|pid| pid as i32);

        Ok(Self {
            child,
            #[cfg(unix)]
            pgid,
            reaped: false,
        })
    }

    pub fn id(&self) -> Option<u32> {
        self.child.id()
    }

    #[cfg(unix)]
    pub fn pgid(&self) -> Option<i32> {
        self.pgid
    }

    pub fn take_stdout(&mut self) -> Option<tokio::process::ChildStdout> {
        self.child.stdout.take()
    }

    pub fn take_stderr(&mut self) -> Option<tokio::process::ChildStderr> {
        self.child.stderr.take()
    }

    pub fn try_wait(&mut self) -> Result<Option<std::process::ExitStatus>> {
        let status = self.child.try_wait()?;
        if status.is_some() {
            self.reaped = true;
        }
        Ok(status)
    }

    pub async fn wait(&mut self) -> Result<std::process::ExitStatus> {
        let status = self.child.wait().await?;
        self.reaped = true;
        Ok(status)
    }

    /// Terminates the entire process group (`-pgid`) by sending `SIGTERM`, waiting
    /// up to `grace`, and escalating to `SIGKILL` if any process in the group remains.
    pub async fn terminate_group(&mut self, grace: Duration) -> Result<Option<i32>> {
        #[cfg(unix)]
        {
            let mut exit_code = None;
            if !self.reaped {
                if let Some(status) = self.child.try_wait()? {
                    self.reaped = true;
                    exit_code = status.code();
                }
            }

            if let Some(pgid) = self.pgid.filter(|&p| p > 0) {
                if !self.reaped || process_group_exists(pgid) {
                    // Safety: pgid > 0 is the isolated session/process group ID from setsid().
                    unsafe {
                        libc::kill(-pgid, libc::SIGTERM);
                    }

                    let deadline = tokio::time::Instant::now() + grace;
                    loop {
                        if !self.reaped {
                            if let Some(status) = self.child.try_wait()? {
                                self.reaped = true;
                                exit_code = status.code();
                            }
                        }
                        if self.reaped && !process_group_exists(pgid) {
                            break;
                        }
                        if tokio::time::Instant::now() >= deadline {
                            break;
                        }
                        tokio::time::sleep(Duration::from_millis(20)).await;
                    }

                    if !self.reaped || process_group_exists(pgid) {
                        // Safety: pgid > 0 is the isolated session/process group ID from setsid().
                        unsafe {
                            libc::kill(-pgid, libc::SIGKILL);
                        }
                        if !self.reaped {
                            let status = self.child.wait().await?;
                            self.reaped = true;
                            exit_code = status.code();
                        }
                        let kill_deadline =
                            tokio::time::Instant::now() + Duration::from_millis(250);
                        while process_group_exists(pgid)
                            && tokio::time::Instant::now() < kill_deadline
                        {
                            tokio::time::sleep(Duration::from_millis(10)).await;
                        }
                    }
                }
            }

            Ok(exit_code)
        }

        #[cfg(not(unix))]
        {
            if self.reaped {
                return Ok(None);
            }
            if let Some(status) = self.child.try_wait()? {
                self.reaped = true;
                return Ok(status.code());
            }

            let deadline = tokio::time::Instant::now() + grace;
            while tokio::time::Instant::now() < deadline {
                if let Some(status) = self.child.try_wait()? {
                    self.reaped = true;
                    return Ok(status.code());
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }

            let _ = self.child.kill().await;
            let status = self.child.wait().await?;
            self.reaped = true;
            Ok(status.code())
        }
    }
}

impl Drop for ManagedChild {
    fn drop(&mut self) {
        if self.reaped {
            return;
        }
        #[cfg(unix)]
        if let Some(pgid) = self.pgid.filter(|&p| p > 0) {
            // Safety: pgid > 0 is the isolated session/process group ID from setsid().
            unsafe {
                libc::kill(-pgid, libc::SIGKILL);
            }
        }
        let _ = self.child.start_kill();
        let _ = self.child.try_wait();
    }
}

#[cfg(unix)]
fn process_group_exists(pgid: i32) -> bool {
    if pgid <= 0 {
        return false;
    }
    // Safety: probing process group existence with signal 0 sends no signal.
    let rc = unsafe { libc::kill(-pgid, 0) };
    if rc == 0 {
        return true;
    }
    std::io::Error::last_os_error().raw_os_error() != Some(libc::ESRCH)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[tokio::test]
    async fn test_managed_child_terminates_process_group_without_orphans() {
        let mut cmd = tokio::process::Command::new("sh");
        cmd.arg("-c").arg("sleep 60 & sleep 60");

        let mut child = ManagedChild::spawn_isolated(cmd).expect("spawn_isolated should succeed");
        let pgid = child.pgid().expect("pgid should be recorded");
        assert!(pgid > 0);

        // Give the shell a brief moment to fork the background sleep 60.
        tokio::time::sleep(Duration::from_millis(100)).await;

        let _ = child
            .terminate_group(Duration::from_millis(200))
            .await
            .expect("terminate_group should succeed");

        // Verify neither parent nor background `sleep 60` survives.
        let rc = unsafe { libc::kill(-pgid, 0) };
        assert_eq!(rc, -1, "expected process group {pgid} to be gone");
        assert_eq!(
            std::io::Error::last_os_error().raw_os_error(),
            Some(libc::ESRCH),
            "expected ESRCH for terminated process group"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn test_managed_child_cleans_up_orphans_when_leader_already_exited() {
        let mut cmd = tokio::process::Command::new("sh");
        cmd.arg("-c").arg("sleep 60 & exit 0");

        let mut child = ManagedChild::spawn_isolated(cmd).expect("spawn_isolated should succeed");
        let pgid = child.pgid().expect("pgid should be recorded");

        // Wait for `sh` to exit while leaving `sleep 60` running in the group.
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert!(process_group_exists(pgid));

        let code = child
            .terminate_group(Duration::from_millis(100))
            .await
            .expect("terminate_group should succeed");
        assert_eq!(code, Some(0));
        assert!(
            !process_group_exists(pgid),
            "expected background sleep in pgid {pgid} to be terminated"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn test_managed_child_drop_kills_process_group() {
        let mut cmd = tokio::process::Command::new("sh");
        cmd.arg("-c").arg("sleep 60 & sleep 60");

        let child = ManagedChild::spawn_isolated(cmd).expect("spawn_isolated should succeed");
        let pgid = child.pgid().expect("pgid should be recorded");
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert!(process_group_exists(pgid));

        drop(child);

        // Give the kernel a brief moment to complete SIGKILL teardown after Drop.
        let deadline = tokio::time::Instant::now() + Duration::from_millis(250);
        while process_group_exists(pgid) && tokio::time::Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(
            !process_group_exists(pgid),
            "expected Drop to kill process group {pgid}"
        );
    }
}
