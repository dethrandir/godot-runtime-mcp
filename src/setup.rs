use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{json, Map as JsonMap, Value as JsonValue};

use crate::error::{McpError, Result};

pub const SERVER_NAME: &str = "godot-runtime-mcp";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ConfigFormat {
    Json,
    Toml,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AgentTarget {
    pub id: &'static str,
    pub display_name: &'static str,
    pub config_rel_path: &'static str,
    pub format: ConfigFormat,
    pub root_key: &'static str,
    pub cli_bin: Option<&'static str>,
}

pub const AGENT_TARGETS: [AgentTarget; 17] = [
    AgentTarget {
        id: "claude",
        display_name: "Claude Code",
        config_rel_path: ".claude.json",
        format: ConfigFormat::Json,
        root_key: "mcpServers",
        cli_bin: Some("claude"),
    },
    AgentTarget {
        id: "codex",
        display_name: "Codex",
        config_rel_path: ".codex/config.toml",
        format: ConfigFormat::Toml,
        root_key: "mcp_servers",
        cli_bin: Some("codex"),
    },
    AgentTarget {
        id: "opencode",
        display_name: "OpenCode",
        config_rel_path: ".config/opencode/opencode.json",
        format: ConfigFormat::Json,
        root_key: "mcp",
        cli_bin: Some("opencode"),
    },
    AgentTarget {
        id: "antigravity",
        display_name: "Antigravity",
        config_rel_path: ".gemini/antigravity/mcp_config.json",
        format: ConfigFormat::Json,
        root_key: "mcpServers",
        cli_bin: None,
    },
    AgentTarget {
        id: "antigravity-cli",
        display_name: "Antigravity CLI",
        config_rel_path: ".gemini/config/mcp_config.json",
        format: ConfigFormat::Json,
        root_key: "mcpServers",
        cli_bin: Some("agy"),
    },
    AgentTarget {
        id: "gemini",
        display_name: "Gemini CLI",
        config_rel_path: ".gemini/settings.json",
        format: ConfigFormat::Json,
        root_key: "mcpServers",
        cli_bin: Some("gemini"),
    },
    AgentTarget {
        id: "cursor",
        display_name: "Cursor",
        config_rel_path: ".cursor/mcp.json",
        format: ConfigFormat::Json,
        root_key: "mcpServers",
        cli_bin: Some("cursor"),
    },
    AgentTarget {
        id: "vscode",
        display_name: "VS Code",
        config_rel_path: ".config/Code/User/mcp.json",
        format: ConfigFormat::Json,
        root_key: "servers",
        cli_bin: Some("code"),
    },
    AgentTarget {
        id: "cline",
        display_name: "Cline",
        config_rel_path: ".config/Code/User/globalStorage/saoudrizwan.claude-dev/settings/cline_mcp_settings.json",
        format: ConfigFormat::Json,
        root_key: "mcpServers",
        cli_bin: None,
    },
    AgentTarget {
        id: "windsurf",
        display_name: "Windsurf",
        config_rel_path: ".codeium/windsurf/mcp_config.json",
        format: ConfigFormat::Json,
        root_key: "mcpServers",
        cli_bin: None,
    },
    AgentTarget {
        id: "zed",
        display_name: "Zed",
        config_rel_path: ".config/zed/settings.json",
        format: ConfigFormat::Json,
        root_key: "context_servers",
        cli_bin: Some("zed"),
    },
    AgentTarget {
        id: "pi",
        display_name: "Pi",
        config_rel_path: ".pi/agent/mcp.json",
        format: ConfigFormat::Json,
        root_key: "mcpServers",
        cli_bin: Some("pi"),
    },
    AgentTarget {
        id: "omp",
        display_name: "OMP",
        config_rel_path: ".omp/mcp.json",
        format: ConfigFormat::Json,
        root_key: "mcpServers",
        cli_bin: Some("omp"),
    },
    AgentTarget {
        id: "kiro",
        display_name: "Kiro",
        config_rel_path: ".kiro/settings/mcp.json",
        format: ConfigFormat::Json,
        root_key: "mcpServers",
        cli_bin: Some("kiro"),
    },
    AgentTarget {
        id: "qwen",
        display_name: "Qwen Code",
        config_rel_path: ".qwen/settings.json",
        format: ConfigFormat::Json,
        root_key: "mcpServers",
        cli_bin: Some("qwen"),
    },
    AgentTarget {
        id: "copilot-cli",
        display_name: "Copilot CLI",
        config_rel_path: ".copilot/mcp-config.json",
        format: ConfigFormat::Json,
        root_key: "mcpServers",
        cli_bin: Some("copilot"),
    },
    AgentTarget {
        id: "zcode",
        display_name: "ZCode",
        config_rel_path: ".zcode/cli/config.json",
        format: ConfigFormat::Json,
        root_key: "mcp.servers",
        cli_bin: Some("zcode"),
    },
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SetupActionStatus {
    Created,
    Updated,
    Unchanged,
    Removed,
    NotPresent,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SetupActionReport {
    pub agent_id: String,
    pub display_name: String,
    pub config_path: PathBuf,
    pub backup_path: Option<PathBuf>,
    pub dry_run: bool,
    pub uninstall: bool,
    pub status: SetupActionStatus,
    pub diff_preview: String,
}

#[derive(Debug, Clone, Default)]
pub struct SetupEnv {
    pub xdg_config_home: Option<PathBuf>,
    pub opencode_config_dir: Option<PathBuf>,
    pub codex_home: Option<PathBuf>,
    pub claude_config_dir: Option<PathBuf>,
    pub gemini_cli_home: Option<PathBuf>,
    pub kiro_home: Option<PathBuf>,
    pub qwen_home: Option<PathBuf>,
    pub copilot_home: Option<PathBuf>,
    pub appdata: Option<PathBuf>,
    pub path_dirs: Vec<PathBuf>,
}

impl SetupEnv {
    pub fn empty() -> Self {
        Self::default()
    }

    pub fn from_process() -> Self {
        fn non_empty_path(name: &str) -> Option<PathBuf> {
            std::env::var_os(name)
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
        }

        let path_dirs = std::env::var_os("PATH")
            .map(|p| std::env::split_paths(&p).collect())
            .unwrap_or_default();

        Self {
            xdg_config_home: non_empty_path("XDG_CONFIG_HOME"),
            opencode_config_dir: non_empty_path("OPENCODE_CONFIG_DIR"),
            codex_home: non_empty_path("CODEX_HOME"),
            claude_config_dir: non_empty_path("CLAUDE_CONFIG_DIR"),
            gemini_cli_home: non_empty_path("GEMINI_CLI_HOME"),
            kiro_home: non_empty_path("KIRO_HOME"),
            qwen_home: non_empty_path("QWEN_HOME"),
            copilot_home: non_empty_path("COPILOT_HOME"),
            appdata: non_empty_path("APPDATA"),
            path_dirs,
        }
    }
}

pub fn known_agents() -> &'static [AgentTarget] {
    &AGENT_TARGETS
}

pub fn find_agent(id: &str) -> Option<&'static AgentTarget> {
    let needle = id.trim().to_ascii_lowercase();
    AGENT_TARGETS.iter().find(|target| target.id == needle)
}

fn vscode_user_dir(home_dir: &Path, env: &SetupEnv) -> PathBuf {
    #[cfg(target_os = "windows")]
    {
        env.appdata
            .clone()
            .unwrap_or_else(|| home_dir.join("AppData").join("Roaming"))
            .join("Code")
            .join("User")
    }
    #[cfg(target_os = "macos")]
    {
        let _ = env;
        home_dir
            .join("Library")
            .join("Application Support")
            .join("Code")
            .join("User")
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        env.xdg_config_home
            .clone()
            .unwrap_or_else(|| home_dir.join(".config"))
            .join("Code")
            .join("User")
    }
}

pub fn resolve_agent_config_path(target: &AgentTarget, home_dir: &Path) -> PathBuf {
    resolve_agent_config_path_with_env(target, home_dir, &SetupEnv::from_process())
}

pub fn resolve_agent_config_path_with_env(
    target: &AgentTarget,
    home_dir: &Path,
    env: &SetupEnv,
) -> PathBuf {
    match target.id {
        "opencode" => {
            let dir = env
                .opencode_config_dir
                .clone()
                .or_else(|| env.xdg_config_home.as_ref().map(|d| d.join("opencode")))
                .unwrap_or_else(|| home_dir.join(".config").join("opencode"));
            let jsonc = dir.join("opencode.jsonc");
            if jsonc.exists() {
                jsonc
            } else {
                dir.join("opencode.json")
            }
        }
        "codex" => env
            .codex_home
            .as_ref()
            .map(|d| d.join("config.toml"))
            .unwrap_or_else(|| home_dir.join(target.config_rel_path)),
        "claude" => match &env.claude_config_dir {
            Some(dir) => {
                let dot_cfg = dir.join(".claude.json");
                if dot_cfg.exists() {
                    dot_cfg
                } else if dir.join("claude.json").exists() {
                    dir.join("claude.json")
                } else {
                    dot_cfg
                }
            }
            None => home_dir.join(target.config_rel_path),
        },
        "gemini" => match &env.gemini_cli_home {
            Some(dir) => {
                if dir.join(".gemini").is_dir() || dir.join(".gemini/settings.json").exists() {
                    dir.join(".gemini").join("settings.json")
                } else {
                    dir.join("settings.json")
                }
            }
            None => home_dir.join(target.config_rel_path),
        },
        "kiro" => env
            .kiro_home
            .as_ref()
            .map(|d| d.join("settings").join("mcp.json"))
            .unwrap_or_else(|| home_dir.join(target.config_rel_path)),
        "qwen" => env
            .qwen_home
            .as_ref()
            .map(|d| d.join("settings.json"))
            .unwrap_or_else(|| home_dir.join(target.config_rel_path)),
        "copilot-cli" => env
            .copilot_home
            .as_ref()
            .map(|d| d.join("mcp-config.json"))
            .unwrap_or_else(|| home_dir.join(target.config_rel_path)),
        "vscode" => vscode_user_dir(home_dir, env).join("mcp.json"),
        "cline" => vscode_user_dir(home_dir, env)
            .join("globalStorage")
            .join("saoudrizwan.claude-dev")
            .join("settings")
            .join("cline_mcp_settings.json"),
        "zed" => {
            #[cfg(not(any(target_os = "windows", target_os = "macos")))]
            {
                env.xdg_config_home
                    .clone()
                    .unwrap_or_else(|| home_dir.join(".config"))
                    .join("zed")
                    .join("settings.json")
            }
            #[cfg(any(target_os = "windows", target_os = "macos"))]
            {
                home_dir.join(target.config_rel_path)
            }
        }
        _ => home_dir.join(target.config_rel_path),
    }
}

fn is_executable_file(path: &Path) -> bool {
    let Ok(meta) = std::fs::metadata(path) else {
        return false;
    };
    if !meta.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        (meta.permissions().mode() & 0o111) != 0
    }
    #[cfg(not(unix))]
    {
        true
    }
}

fn is_executable_in_dirs(bin: &str, dirs: &[PathBuf]) -> bool {
    dirs.iter().any(|dir| {
        #[cfg(windows)]
        {
            is_executable_file(&dir.join(bin))
                || ["exe", "cmd", "bat"]
                    .iter()
                    .any(|ext| is_executable_file(&dir.join(format!("{bin}.{ext}"))))
        }
        #[cfg(not(windows))]
        {
            is_executable_file(&dir.join(bin))
        }
    })
}

pub fn is_agent_detected(target: &AgentTarget, home_dir: &Path) -> bool {
    is_agent_detected_with_env(target, home_dir, &SetupEnv::from_process())
}

pub fn is_agent_detected_with_env(target: &AgentTarget, home_dir: &Path, env: &SetupEnv) -> bool {
    let cfg_path = resolve_agent_config_path_with_env(target, home_dir, env);
    if cfg_path.exists() {
        return true;
    }
    if target.id == "claude"
        && (home_dir.join(".claude").is_dir()
            || env.claude_config_dir.as_ref().is_some_and(|d| d.is_dir()))
    {
        return true;
    }
    if let Some(parent) = cfg_path.parent() {
        let is_shared_root = parent == home_dir
            || parent == home_dir.join(".config")
            || env.xdg_config_home.as_deref() == Some(parent);
        if !is_shared_root && parent.is_dir() {
            return true;
        }
    }
    target
        .cli_bin
        .is_some_and(|bin| is_executable_in_dirs(bin, &env.path_dirs))
}

pub fn detect_agents(home_dir: &Path) -> Vec<&'static AgentTarget> {
    detect_agents_with_env(home_dir, &SetupEnv::from_process())
}

pub fn detect_agents_with_env(home_dir: &Path, env: &SetupEnv) -> Vec<&'static AgentTarget> {
    AGENT_TARGETS
        .iter()
        .filter(|target| is_agent_detected_with_env(target, home_dir, env))
        .collect()
}

pub fn render_mcp_snippet(binary_path: &Path) -> String {
    let bin = binary_path.to_string_lossy();
    let snippet = json!({
        "mcpServers": {
            SERVER_NAME: {
                "command": bin,
                "args": ["serve"],
            }
        }
    });
    serde_json::to_string_pretty(&snippet).unwrap_or_default()
}

pub fn apply_agent_setup(
    target: &AgentTarget,
    config_path: &Path,
    binary_path: &Path,
    dry_run: bool,
    uninstall: bool,
) -> Result<SetupActionReport> {
    let existed = config_path.exists();

    if uninstall && !existed {
        return Ok(SetupActionReport {
            agent_id: target.id.to_string(),
            display_name: target.display_name.to_string(),
            config_path: config_path.to_path_buf(),
            backup_path: None,
            dry_run,
            uninstall,
            status: SetupActionStatus::NotPresent,
            diff_preview: format!(
                "# {} ({}): config file absent, nothing to remove\n",
                target.display_name,
                config_path.display()
            ),
        });
    }

    let original_bytes = if existed {
        Some(std::fs::read(config_path)?)
    } else {
        None
    };

    let original_text = match &original_bytes {
        Some(bytes) => Some(
            std::str::from_utf8(bytes)
                .map_err(|e| {
                    McpError::Config(format!(
                        "config file {} is not valid UTF-8: {e}",
                        config_path.display()
                    ))
                })?
                .to_string(),
        ),
        None => None,
    };

    let (status, updated_text) = match target.format {
        ConfigFormat::Json => transform_json_config(
            target,
            config_path,
            original_text.as_deref(),
            binary_path,
            uninstall,
        )?,
        ConfigFormat::Toml => transform_toml_config(
            target,
            config_path,
            original_text.as_deref(),
            binary_path,
            uninstall,
        )?,
    };

    let mut diff_preview = build_diff_preview(
        config_path,
        original_text.as_deref().unwrap_or(""),
        updated_text.as_deref().unwrap_or(""),
    );

    if matches!(
        status,
        SetupActionStatus::Unchanged | SetupActionStatus::NotPresent
    ) {
        if diff_preview.is_empty() {
            diff_preview = format!(
                "# {} ({}): no changes needed\n",
                target.display_name,
                config_path.display()
            );
        }
        return Ok(SetupActionReport {
            agent_id: target.id.to_string(),
            display_name: target.display_name.to_string(),
            config_path: config_path.to_path_buf(),
            backup_path: None,
            dry_run,
            uninstall,
            status,
            diff_preview,
        });
    }

    let new_text = updated_text.expect("non-noop status must produce updated text");

    if dry_run {
        return Ok(SetupActionReport {
            agent_id: target.id.to_string(),
            display_name: target.display_name.to_string(),
            config_path: config_path.to_path_buf(),
            backup_path: None,
            dry_run,
            uninstall,
            status,
            diff_preview,
        });
    }

    let backup_path = if let Some(bytes) = original_bytes {
        let bak = backup_path_for(config_path);
        std::fs::write(&bak, bytes)?;
        Some(bak)
    } else {
        None
    };

    if let Some(parent) = config_path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)?;
        }
    }
    std::fs::write(config_path, new_text.as_bytes())?;

    Ok(SetupActionReport {
        agent_id: target.id.to_string(),
        display_name: target.display_name.to_string(),
        config_path: config_path.to_path_buf(),
        backup_path,
        dry_run,
        uninstall,
        status,
        diff_preview,
    })
}

/// Strips JSONC `//` line comments, `/* ... */` block comments, and trailing commas
/// before `}` or `]`, while preserving string literals and escape sequences.
pub fn strip_jsonc(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut no_comments = Vec::with_capacity(bytes.len());
    let mut i = 0;
    let mut in_string = false;

    while i < bytes.len() {
        let b = bytes[i];
        if in_string {
            no_comments.push(b);
            if b == b'\\' && i + 1 < bytes.len() {
                i += 1;
                no_comments.push(bytes[i]);
            } else if b == b'"' {
                in_string = false;
            }
            i += 1;
            continue;
        }

        if b == b'"' {
            in_string = true;
            no_comments.push(b);
            i += 1;
        } else if b == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'/' {
            i += 2;
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
        } else if b == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'*' {
            i += 2;
            while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                if bytes[i] == b'\n' {
                    no_comments.push(b'\n');
                }
                i += 1;
            }
            i = (i + 2).min(bytes.len());
        } else {
            no_comments.push(b);
            i += 1;
        }
    }

    let mut out = Vec::with_capacity(no_comments.len());
    let mut j = 0;
    in_string = false;
    let mut prev_non_ws: Option<u8> = None;

    while j < no_comments.len() {
        let b = no_comments[j];
        if in_string {
            out.push(b);
            if b == b'\\' && j + 1 < no_comments.len() {
                j += 1;
                out.push(no_comments[j]);
            } else if b == b'"' {
                in_string = false;
                prev_non_ws = Some(b'"');
            }
            j += 1;
            continue;
        }

        if b == b'"' {
            in_string = true;
            out.push(b);
            j += 1;
            continue;
        }

        if b == b',' {
            let mut k = j + 1;
            while k < no_comments.len() && matches!(no_comments[k], b' ' | b'\t' | b'\n' | b'\r') {
                k += 1;
            }
            let is_trailing = k < no_comments.len()
                && matches!(no_comments[k], b'}' | b']')
                && !matches!(prev_non_ws, None | Some(b'{') | Some(b'[') | Some(b','));
            if is_trailing {
                j += 1;
                continue;
            }
        }

        out.push(b);
        if !matches!(b, b' ' | b'\t' | b'\n' | b'\r') {
            prev_non_ws = Some(b);
        }
        j += 1;
    }

    String::from_utf8(out).expect("strip_jsonc preserves UTF-8 boundaries")
}

fn serialize_json_pretty(root: &JsonValue, config_path: &Path) -> Result<String> {
    let mut serialized = serde_json::to_string_pretty(root).map_err(|e| {
        McpError::Config(format!(
            "failed to serialize JSON for {}: {e}",
            config_path.display()
        ))
    })?;
    serialized.push('\n');
    Ok(serialized)
}

fn transform_zcode_json_config(
    config_path: &Path,
    root: &mut JsonValue,
    existed_file: bool,
    binary_path: &Path,
    uninstall: bool,
) -> Result<(SetupActionStatus, Option<String>)> {
    let root_obj = root.as_object_mut().ok_or_else(|| {
        McpError::Config(format!(
            "expected top-level JSON object in {}",
            config_path.display()
        ))
    })?;

    if uninstall {
        let Some(mcp) = root_obj.get_mut("mcp") else {
            return Ok((SetupActionStatus::NotPresent, None));
        };
        let mcp_obj = mcp.as_object_mut().ok_or_else(|| {
            McpError::Config(format!(
                "expected JSON object for 'mcp' in {}",
                config_path.display()
            ))
        })?;
        let Some(servers) = mcp_obj.get_mut("servers") else {
            return Ok((SetupActionStatus::NotPresent, None));
        };
        let servers_obj = servers.as_object_mut().ok_or_else(|| {
            McpError::Config(format!(
                "expected JSON object for 'mcp.servers' in {}",
                config_path.display()
            ))
        })?;
        if servers_obj.remove(SERVER_NAME).is_none() {
            return Ok((SetupActionStatus::NotPresent, None));
        }
        return Ok((
            SetupActionStatus::Removed,
            Some(serialize_json_pretty(root, config_path)?),
        ));
    }

    let zcode_target = find_agent("zcode").expect("zcode target must exist");
    let entry = build_json_server_entry(zcode_target, binary_path);

    if let Some(mcp_val) = root_obj.get("mcp") {
        let mcp_obj = mcp_val.as_object().ok_or_else(|| {
            McpError::Config(format!(
                "expected JSON object for 'mcp' in {}",
                config_path.display()
            ))
        })?;
        if let Some(servers_val) = mcp_obj.get("servers") {
            if !servers_val.is_object() {
                return Err(McpError::Config(format!(
                    "expected JSON object for 'mcp.servers' in {}",
                    config_path.display()
                )));
            }
        }
    }
    if let Some(features_val) = root_obj.get("features") {
        if !features_val.is_object() {
            return Err(McpError::Config(format!(
                "expected JSON object for 'features' in {}",
                config_path.display()
            )));
        }
    }

    let entry_matches = root_obj
        .get("mcp")
        .and_then(|v| v.as_object())
        .and_then(|m| m.get("servers"))
        .and_then(|v| v.as_object())
        .and_then(|s| s.get(SERVER_NAME))
        == Some(&entry);
    let feature_enabled = root_obj
        .get("features")
        .and_then(|v| v.as_object())
        .and_then(|f| f.get("mcp"))
        == Some(&json!(true));

    if entry_matches && feature_enabled {
        return Ok((SetupActionStatus::Unchanged, None));
    }

    let mcp_obj = root_obj
        .entry("mcp".to_string())
        .or_insert_with(|| JsonValue::Object(JsonMap::new()))
        .as_object_mut()
        .expect("validated mcp object");
    let servers_obj = mcp_obj
        .entry("servers".to_string())
        .or_insert_with(|| JsonValue::Object(JsonMap::new()))
        .as_object_mut()
        .expect("validated mcp.servers object");
    let had_entry = servers_obj.contains_key(SERVER_NAME);
    servers_obj.insert(SERVER_NAME.to_string(), entry);

    let features_obj = root_obj
        .entry("features".to_string())
        .or_insert_with(|| JsonValue::Object(JsonMap::new()))
        .as_object_mut()
        .expect("validated features object");
    features_obj.insert("mcp".to_string(), json!(true));

    let status = if existed_file || had_entry {
        SetupActionStatus::Updated
    } else {
        SetupActionStatus::Created
    };
    Ok((status, Some(serialize_json_pretty(root, config_path)?)))
}

fn transform_json_config(
    target: &AgentTarget,
    config_path: &Path,
    original_text: Option<&str>,
    binary_path: &Path,
    uninstall: bool,
) -> Result<(SetupActionStatus, Option<String>)> {
    let mut root: JsonValue = match original_text {
        Some(raw) => {
            let trimmed = raw.trim_start_matches('\u{FEFF}');
            if trimmed.trim().is_empty() {
                JsonValue::Object(JsonMap::new())
            } else {
                let stripped = strip_jsonc(trimmed);
                if stripped.trim().is_empty() {
                    JsonValue::Object(JsonMap::new())
                } else {
                    serde_json::from_str(&stripped).map_err(|e| {
                        McpError::Config(format!(
                            "malformed JSON in {}: {e}",
                            config_path.display()
                        ))
                    })?
                }
            }
        }
        None => JsonValue::Object(JsonMap::new()),
    };

    let existed_file = original_text.is_some();
    if target.id == "zcode" {
        return transform_zcode_json_config(
            config_path,
            &mut root,
            existed_file,
            binary_path,
            uninstall,
        );
    }

    let root_obj = root.as_object_mut().ok_or_else(|| {
        McpError::Config(format!(
            "expected top-level JSON object in {}",
            config_path.display()
        ))
    })?;

    if uninstall {
        let Some(section) = root_obj.get_mut(target.root_key) else {
            return Ok((SetupActionStatus::NotPresent, None));
        };
        let section_obj = section.as_object_mut().ok_or_else(|| {
            McpError::Config(format!(
                "expected JSON object for '{}' in {}",
                target.root_key,
                config_path.display()
            ))
        })?;
        if section_obj.remove(SERVER_NAME).is_none() {
            return Ok((SetupActionStatus::NotPresent, None));
        }
        return Ok((
            SetupActionStatus::Removed,
            Some(serialize_json_pretty(&root, config_path)?),
        ));
    }

    let entry = build_json_server_entry(target, binary_path);

    let section = root_obj
        .entry(target.root_key.to_string())
        .or_insert_with(|| JsonValue::Object(JsonMap::new()));
    let section_obj = section.as_object_mut().ok_or_else(|| {
        McpError::Config(format!(
            "expected JSON object for '{}' in {}",
            target.root_key,
            config_path.display()
        ))
    })?;

    if section_obj.get(SERVER_NAME) == Some(&entry) {
        return Ok((SetupActionStatus::Unchanged, None));
    }

    let had_entry = section_obj.contains_key(SERVER_NAME);
    section_obj.insert(SERVER_NAME.to_string(), entry);

    let status = if existed_file || had_entry {
        SetupActionStatus::Updated
    } else {
        SetupActionStatus::Created
    };
    Ok((status, Some(serialize_json_pretty(&root, config_path)?)))
}

fn transform_toml_config(
    target: &AgentTarget,
    config_path: &Path,
    original_text: Option<&str>,
    binary_path: &Path,
    uninstall: bool,
) -> Result<(SetupActionStatus, Option<String>)> {
    let mut root: toml::Table = match original_text {
        Some(raw) => {
            let trimmed = raw.trim_start_matches('\u{FEFF}');
            if trimmed.trim().is_empty() {
                toml::Table::new()
            } else {
                trimmed.parse::<toml::Table>().map_err(|e| {
                    McpError::Config(format!("malformed TOML in {}: {e}", config_path.display()))
                })?
            }
        }
        None => toml::Table::new(),
    };

    if uninstall {
        let Some(section) = root.get_mut(target.root_key) else {
            return Ok((SetupActionStatus::NotPresent, None));
        };
        let section_tbl = section.as_table_mut().ok_or_else(|| {
            McpError::Config(format!(
                "expected TOML table for '{}' in {}",
                target.root_key,
                config_path.display()
            ))
        })?;
        if section_tbl.remove(SERVER_NAME).is_none() {
            return Ok((SetupActionStatus::NotPresent, None));
        }
        let serialized = toml::to_string_pretty(&root).map_err(|e| {
            McpError::Config(format!(
                "failed to serialize TOML for {}: {e}",
                config_path.display()
            ))
        })?;
        return Ok((SetupActionStatus::Removed, Some(serialized)));
    }

    let existed_file = original_text.is_some();
    let entry = build_toml_server_entry(binary_path);

    let section = root
        .entry(target.root_key.to_string())
        .or_insert_with(|| toml::Value::Table(toml::Table::new()));
    let section_tbl = section.as_table_mut().ok_or_else(|| {
        McpError::Config(format!(
            "expected TOML table for '{}' in {}",
            target.root_key,
            config_path.display()
        ))
    })?;

    if section_tbl.get(SERVER_NAME) == Some(&entry) {
        return Ok((SetupActionStatus::Unchanged, None));
    }

    let had_entry = section_tbl.contains_key(SERVER_NAME);
    section_tbl.insert(SERVER_NAME.to_string(), entry);

    let serialized = toml::to_string_pretty(&root).map_err(|e| {
        McpError::Config(format!(
            "failed to serialize TOML for {}: {e}",
            config_path.display()
        ))
    })?;

    let status = if existed_file || had_entry {
        SetupActionStatus::Updated
    } else {
        SetupActionStatus::Created
    };
    Ok((status, Some(serialized)))
}

fn build_json_server_entry(target: &AgentTarget, binary_path: &Path) -> JsonValue {
    let bin = binary_path.to_string_lossy().into_owned();
    match target.id {
        "opencode" => json!({
            "type": "local",
            "command": [bin, "serve"],
            "enabled": true,
        }),
        "vscode" => json!({
            "type": "stdio",
            "command": bin,
            "args": ["serve"],
        }),
        "zcode" => json!({
            "type": "stdio",
            "enabled": true,
            "command": bin,
            "args": ["serve"],
        }),
        "zed" => json!({
            "command": {
                "path": bin,
                "args": ["serve"],
            }
        }),
        _ => json!({
            "command": bin,
            "args": ["serve"],
        }),
    }
}

fn build_toml_server_entry(binary_path: &Path) -> toml::Value {
    let bin = binary_path.to_string_lossy().into_owned();
    let mut entry = toml::Table::new();
    entry.insert("command".to_string(), toml::Value::String(bin));
    entry.insert(
        "args".to_string(),
        toml::Value::Array(vec![toml::Value::String("serve".to_string())]),
    );
    toml::Value::Table(entry)
}

fn backup_path_for(config_path: &Path) -> PathBuf {
    let mut os = config_path.as_os_str().to_os_string();
    os.push(".bak");
    PathBuf::from(os)
}

fn build_diff_preview(config_path: &Path, old: &str, new: &str) -> String {
    if old == new || new.is_empty() {
        return String::new();
    }
    let mut out = format!(
        "--- {}\n+++ {}\n",
        config_path.display(),
        config_path.display()
    );
    for line in old.lines() {
        out.push_str(&format!("-{line}\n"));
    }
    for line in new.lines() {
        out.push_str(&format!("+{line}\n"));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[cfg(target_os = "macos")]
    #[test]
    fn test_macos_vscode_and_cline_paths() {
        let home = Path::new("/Users/test");
        let env = SetupEnv::empty();
        let code = home.join("Library/Application Support/Code/User");
        assert_eq!(
            resolve_agent_config_path_with_env(find_agent("vscode").unwrap(), home, &env),
            code.join("mcp.json")
        );
        assert_eq!(
            resolve_agent_config_path_with_env(find_agent("cline").unwrap(), home, &env),
            code.join("globalStorage/saoudrizwan.claude-dev/settings/cline_mcp_settings.json")
        );
    }

    #[test]
    fn test_known_agents_contains_all_seventeen_targets() {
        let agents = known_agents();
        assert_eq!(agents.len(), 17);
        for id in [
            "claude",
            "codex",
            "opencode",
            "antigravity",
            "antigravity-cli",
            "gemini",
            "cursor",
            "vscode",
            "cline",
            "windsurf",
            "zed",
            "pi",
            "omp",
            "kiro",
            "qwen",
            "copilot-cli",
            "zcode",
        ] {
            assert!(find_agent(id).is_some(), "missing agent {id}");
        }
    }

    #[test]
    fn test_json_setup_preserves_siblings_creates_backup_and_uninstalls() {
        let dir = TempDir::new().unwrap();
        let cfg_path = dir.path().join(".claude.json");
        let binary_path = Path::new("/usr/local/bin/godot-runtime-mcp");
        let target = find_agent("claude").unwrap();

        let initial = json!({
            "theme": "dark",
            "mcpServers": {
                "other-mcp": {
                    "command": "/usr/bin/other-mcp",
                    "args": ["--stdio"]
                }
            }
        });
        std::fs::write(&cfg_path, serde_json::to_string_pretty(&initial).unwrap()).unwrap();

        // First apply: creates .bak and upserts godot-runtime-mcp alongside other-mcp.
        let report = apply_agent_setup(target, &cfg_path, binary_path, false, false).unwrap();
        assert_eq!(report.status, SetupActionStatus::Updated);
        let bak_path = backup_path_for(&cfg_path);
        assert!(
            bak_path.exists(),
            "expected backup at {}",
            bak_path.display()
        );
        assert_eq!(report.backup_path.as_deref(), Some(bak_path.as_path()));

        let after_first: JsonValue =
            serde_json::from_str(&std::fs::read_to_string(&cfg_path).unwrap()).unwrap();
        assert_eq!(after_first["theme"], "dark");
        assert_eq!(
            after_first["mcpServers"]["other-mcp"]["command"],
            "/usr/bin/other-mcp"
        );
        assert_eq!(
            after_first["mcpServers"]["godot-runtime-mcp"]["command"],
            "/usr/local/bin/godot-runtime-mcp"
        );
        assert_eq!(
            after_first["mcpServers"]["godot-runtime-mcp"]["args"],
            json!(["serve"])
        );

        // Second apply: idempotent.
        let report2 = apply_agent_setup(target, &cfg_path, binary_path, false, false).unwrap();
        assert_eq!(report2.status, SetupActionStatus::Unchanged);

        // Uninstall: removes only godot-runtime-mcp and preserves other-mcp + top-level keys.
        let report3 = apply_agent_setup(target, &cfg_path, binary_path, false, true).unwrap();
        assert_eq!(report3.status, SetupActionStatus::Removed);

        let after_uninstall: JsonValue =
            serde_json::from_str(&std::fs::read_to_string(&cfg_path).unwrap()).unwrap();
        assert_eq!(after_uninstall["theme"], "dark");
        assert!(after_uninstall["mcpServers"]
            .get("godot-runtime-mcp")
            .is_none());
        assert_eq!(
            after_uninstall["mcpServers"]["other-mcp"]["command"],
            "/usr/bin/other-mcp"
        );

        // Second uninstall: clean no-op.
        let report4 = apply_agent_setup(target, &cfg_path, binary_path, false, true).unwrap();
        assert_eq!(report4.status, SetupActionStatus::NotPresent);
    }

    #[test]
    fn test_toml_setup_codex_preserves_siblings_and_uninstalls() {
        let dir = TempDir::new().unwrap();
        let cfg_path = dir.path().join("config.toml");
        let binary_path = Path::new("/usr/local/bin/godot-runtime-mcp");
        let target = find_agent("codex").unwrap();

        let initial_toml = r#"model = "gpt-5"

[mcp_servers.other]
command = "/usr/bin/other"
args = ["run"]
"#;
        std::fs::write(&cfg_path, initial_toml).unwrap();

        let report = apply_agent_setup(target, &cfg_path, binary_path, false, false).unwrap();
        assert_eq!(report.status, SetupActionStatus::Updated);
        assert!(backup_path_for(&cfg_path).exists());

        let parsed: toml::Table = std::fs::read_to_string(&cfg_path)
            .unwrap()
            .parse()
            .expect("valid TOML");
        assert_eq!(parsed["model"].as_str(), Some("gpt-5"));
        let servers = parsed["mcp_servers"].as_table().unwrap();
        assert!(servers.contains_key("other"));
        assert_eq!(
            servers["godot-runtime-mcp"]["command"].as_str(),
            Some("/usr/local/bin/godot-runtime-mcp")
        );
        assert_eq!(
            servers["godot-runtime-mcp"]["args"].as_array().unwrap(),
            &vec![toml::Value::String("serve".to_string())]
        );

        let report_uninstall =
            apply_agent_setup(target, &cfg_path, binary_path, false, true).unwrap();
        assert_eq!(report_uninstall.status, SetupActionStatus::Removed);

        let after_uninstall: toml::Table = std::fs::read_to_string(&cfg_path)
            .unwrap()
            .parse()
            .expect("valid TOML after uninstall");
        let servers_after = after_uninstall["mcp_servers"].as_table().unwrap();
        assert!(servers_after.contains_key("other"));
        assert!(!servers_after.contains_key("godot-runtime-mcp"));
    }

    #[test]
    fn test_malformed_json_aborts_without_corrupting_file() {
        let dir = TempDir::new().unwrap();
        let cfg_path = dir.path().join("mcp.json");
        let invalid_bytes = b"{ broken";
        std::fs::write(&cfg_path, invalid_bytes).unwrap();

        let target = find_agent("cursor").unwrap();
        let err = apply_agent_setup(
            target,
            &cfg_path,
            Path::new("/usr/local/bin/godot-runtime-mcp"),
            false,
            false,
        )
        .unwrap_err();
        assert!(
            matches!(err, McpError::Config(_)),
            "expected Config error, got {err:?}"
        );
        assert!(!backup_path_for(&cfg_path).exists());
        assert_eq!(std::fs::read(&cfg_path).unwrap(), invalid_bytes);
    }

    #[test]
    fn test_malformed_toml_aborts_without_corrupting_file() {
        let dir = TempDir::new().unwrap();
        let cfg_path = dir.path().join("config.toml");
        let invalid_bytes = b"[mcp_servers\nbroken = ";
        std::fs::write(&cfg_path, invalid_bytes).unwrap();

        let target = find_agent("codex").unwrap();
        let err = apply_agent_setup(
            target,
            &cfg_path,
            Path::new("/usr/local/bin/godot-runtime-mcp"),
            false,
            false,
        )
        .unwrap_err();
        assert!(
            matches!(err, McpError::Config(_)),
            "expected Config error, got {err:?}"
        );
        assert!(!backup_path_for(&cfg_path).exists());
        assert_eq!(std::fs::read(&cfg_path).unwrap(), invalid_bytes);
    }

    #[test]
    fn test_dry_run_makes_zero_filesystem_changes() {
        let dir = TempDir::new().unwrap();
        let cfg_path = dir.path().join("nested").join("mcp_config.json");
        let target = find_agent("antigravity").unwrap();

        let report = apply_agent_setup(
            target,
            &cfg_path,
            Path::new("/usr/local/bin/godot-runtime-mcp"),
            true,
            false,
        )
        .unwrap();
        assert!(report.dry_run);
        assert_eq!(report.status, SetupActionStatus::Created);
        assert!(report.diff_preview.contains("godot-runtime-mcp"));
        assert!(!cfg_path.exists());
        assert!(!cfg_path.parent().unwrap().exists());
        assert!(!backup_path_for(&cfg_path).exists());
    }

    #[test]
    fn test_opencode_vscode_zed_and_zcode_schemas() {
        let dir = TempDir::new().unwrap();
        let bin = Path::new("/opt/bin/godot-runtime-mcp");

        let oc_path = dir.path().join("opencode.json");
        apply_agent_setup(find_agent("opencode").unwrap(), &oc_path, bin, false, false).unwrap();
        let oc: JsonValue =
            serde_json::from_str(&std::fs::read_to_string(&oc_path).unwrap()).unwrap();
        assert_eq!(
            oc["mcp"]["godot-runtime-mcp"],
            json!({
                "type": "local",
                "command": ["/opt/bin/godot-runtime-mcp", "serve"],
                "enabled": true,
            })
        );

        let vsc_path = dir.path().join("vscode-mcp.json");
        apply_agent_setup(find_agent("vscode").unwrap(), &vsc_path, bin, false, false).unwrap();
        let vsc: JsonValue =
            serde_json::from_str(&std::fs::read_to_string(&vsc_path).unwrap()).unwrap();
        assert_eq!(
            vsc["servers"]["godot-runtime-mcp"],
            json!({
                "type": "stdio",
                "command": "/opt/bin/godot-runtime-mcp",
                "args": ["serve"],
            })
        );

        let zed_path = dir.path().join("zed.json");
        apply_agent_setup(find_agent("zed").unwrap(), &zed_path, bin, false, false).unwrap();
        let zed: JsonValue =
            serde_json::from_str(&std::fs::read_to_string(&zed_path).unwrap()).unwrap();
        assert_eq!(
            zed["context_servers"]["godot-runtime-mcp"],
            json!({
                "command": {
                    "path": "/opt/bin/godot-runtime-mcp",
                    "args": ["serve"],
                }
            })
        );

        let zcode_path = dir.path().join(".zcode/cli/config.json");
        std::fs::create_dir_all(zcode_path.parent().unwrap()).unwrap();
        std::fs::write(
            &zcode_path,
            serde_json::to_string_pretty(&json!({
                "features": { "telemetry": false },
                "mcp": {
                    "servers": {
                        "other": { "command": "/usr/bin/other", "args": [] }
                    }
                }
            }))
            .unwrap(),
        )
        .unwrap();

        let zcode_target = find_agent("zcode").unwrap();
        let rep = apply_agent_setup(zcode_target, &zcode_path, bin, false, false).unwrap();
        assert_eq!(rep.status, SetupActionStatus::Updated);
        let zcode: JsonValue =
            serde_json::from_str(&std::fs::read_to_string(&zcode_path).unwrap()).unwrap();
        assert_eq!(zcode["features"]["mcp"], json!(true));
        assert_eq!(zcode["features"]["telemetry"], json!(false));
        assert_eq!(
            zcode["mcp"]["servers"]["other"]["command"],
            "/usr/bin/other"
        );
        assert_eq!(
            zcode["mcp"]["servers"]["godot-runtime-mcp"],
            json!({
                "type": "stdio",
                "enabled": true,
                "command": "/opt/bin/godot-runtime-mcp",
                "args": ["serve"],
            })
        );

        let rep_idem = apply_agent_setup(zcode_target, &zcode_path, bin, false, false).unwrap();
        assert_eq!(rep_idem.status, SetupActionStatus::Unchanged);

        let rep_un = apply_agent_setup(zcode_target, &zcode_path, bin, false, true).unwrap();
        assert_eq!(rep_un.status, SetupActionStatus::Removed);
        let zcode_after: JsonValue =
            serde_json::from_str(&std::fs::read_to_string(&zcode_path).unwrap()).unwrap();
        assert_eq!(zcode_after["features"]["mcp"], json!(true));
        assert!(zcode_after["mcp"]["servers"]
            .get("godot-runtime-mcp")
            .is_none());
        assert_eq!(
            zcode_after["mcp"]["servers"]["other"]["command"],
            "/usr/bin/other"
        );
    }

    #[test]
    fn test_empty_and_whitespace_configs_treated_as_empty_tables() {
        let dir = TempDir::new().unwrap();
        let bin = Path::new("/usr/local/bin/godot-runtime-mcp");

        // 0-byte JSON config (e.g., uninitialized ~/.gemini/antigravity/mcp_config.json)
        let ag_path = dir.path().join("mcp_config.json");
        std::fs::write(&ag_path, b"").unwrap();
        let report = apply_agent_setup(
            find_agent("antigravity").unwrap(),
            &ag_path,
            bin,
            false,
            false,
        )
        .unwrap();
        assert_eq!(report.status, SetupActionStatus::Updated);
        let parsed: JsonValue =
            serde_json::from_str(&std::fs::read_to_string(&ag_path).unwrap()).unwrap();
        assert_eq!(
            parsed["mcpServers"]["godot-runtime-mcp"]["command"],
            "/usr/local/bin/godot-runtime-mcp"
        );

        // Whitespace-only JSON
        let ws_json = dir.path().join("ws.json");
        std::fs::write(&ws_json, "   \n\t\r\n ").unwrap();
        let rep_ws =
            apply_agent_setup(find_agent("cursor").unwrap(), &ws_json, bin, false, false).unwrap();
        assert_eq!(rep_ws.status, SetupActionStatus::Updated);

        // 0-byte & whitespace-only TOML
        let empty_toml = dir.path().join("empty.toml");
        std::fs::write(&empty_toml, b"").unwrap();
        let rep_toml =
            apply_agent_setup(find_agent("codex").unwrap(), &empty_toml, bin, false, false)
                .unwrap();
        assert_eq!(rep_toml.status, SetupActionStatus::Updated);

        let ws_toml = dir.path().join("ws.toml");
        std::fs::write(&ws_toml, "  \n\t ").unwrap();
        let rep_ws_toml =
            apply_agent_setup(find_agent("codex").unwrap(), &ws_toml, bin, false, false).unwrap();
        assert_eq!(rep_ws_toml.status, SetupActionStatus::Updated);
    }

    #[test]
    fn test_strip_jsonc_preserves_strings_and_parses_comments_and_trailing_commas() {
        let raw_jsonc = r#"{
  // Top-level line comment
  "url": "http://example.com/a//b", /* inline block comment */
  "note": "keep /* block */ and trailing [1,] and escaped \"// quote\" and \\",
  /* Multi-line
     block comment */
  "mcp": {
    "other": {
      "command": ["other", "--flag",],
    }, // trailing comma after object
  },
}"#;

        let stripped = strip_jsonc(raw_jsonc);
        let val: JsonValue = serde_json::from_str(&stripped).expect("stripped JSONC must parse");
        assert_eq!(val["url"], "http://example.com/a//b");
        assert_eq!(
            val["note"],
            "keep /* block */ and trailing [1,] and escaped \"// quote\" and \\"
        );

        let dir = TempDir::new().unwrap();
        let cfg_path = dir.path().join("opencode.jsonc");
        std::fs::write(&cfg_path, raw_jsonc).unwrap();
        let bin = Path::new("/usr/local/bin/godot-runtime-mcp");

        let report = apply_agent_setup(
            find_agent("opencode").unwrap(),
            &cfg_path,
            bin,
            false,
            false,
        )
        .unwrap();
        assert_eq!(report.status, SetupActionStatus::Updated);

        let after: JsonValue =
            serde_json::from_str(&std::fs::read_to_string(&cfg_path).unwrap()).unwrap();
        assert_eq!(after["url"], "http://example.com/a//b");
        assert_eq!(after["mcp"]["other"]["command"], json!(["other", "--flag"]));
        assert_eq!(
            after["mcp"]["godot-runtime-mcp"],
            json!({
                "type": "local",
                "command": ["/usr/local/bin/godot-runtime-mcp", "serve"],
                "enabled": true,
            })
        );
    }

    #[test]
    fn test_opencode_prefers_jsonc_and_env_overrides() {
        let dir = TempDir::new().unwrap();
        let home = dir.path().join("home");
        let xdg = dir.path().join("xdg");
        let oc_override = dir.path().join("oc_custom");
        let codex_home = dir.path().join("codex_custom");
        let claude_dir = dir.path().join("claude_custom");
        let gemini_home = dir.path().join("gemini_custom");
        let kiro_home = dir.path().join("kiro_custom");
        let qwen_home = dir.path().join("qwen_custom");
        let copilot_home = dir.path().join("copilot_custom");

        std::fs::create_dir_all(home.join(".config/opencode")).unwrap();
        std::fs::create_dir_all(&oc_override).unwrap();
        std::fs::create_dir_all(&gemini_home).unwrap();

        let opencode = find_agent("opencode").unwrap();
        // Default falls back to opencode.json when opencode.jsonc is absent.
        let empty_env = SetupEnv::empty();
        assert_eq!(
            resolve_agent_config_path_with_env(opencode, &home, &empty_env),
            home.join(".config/opencode/opencode.json")
        );

        // Creating opencode.jsonc makes it preferred even if opencode.json also exists.
        std::fs::write(home.join(".config/opencode/opencode.json"), "{}").unwrap();
        std::fs::write(home.join(".config/opencode/opencode.jsonc"), "{}").unwrap();
        assert_eq!(
            resolve_agent_config_path_with_env(opencode, &home, &empty_env),
            home.join(".config/opencode/opencode.jsonc")
        );

        // OPENCODE_CONFIG_DIR overrides XDG_CONFIG_HOME and home.
        let custom_env = SetupEnv {
            xdg_config_home: Some(xdg.clone()),
            opencode_config_dir: Some(oc_override.clone()),
            codex_home: Some(codex_home.clone()),
            claude_config_dir: Some(claude_dir.clone()),
            gemini_cli_home: Some(gemini_home.clone()),
            kiro_home: Some(kiro_home.clone()),
            qwen_home: Some(qwen_home.clone()),
            copilot_home: Some(copilot_home.clone()),
            appdata: Some(dir.path().join("appdata")),
            path_dirs: Vec::new(),
        };
        assert_eq!(
            resolve_agent_config_path_with_env(opencode, &home, &custom_env),
            oc_override.join("opencode.json")
        );
        std::fs::write(oc_override.join("opencode.jsonc"), "{}").unwrap();
        assert_eq!(
            resolve_agent_config_path_with_env(opencode, &home, &custom_env),
            oc_override.join("opencode.jsonc")
        );

        assert_eq!(
            resolve_agent_config_path_with_env(find_agent("codex").unwrap(), &home, &custom_env),
            codex_home.join("config.toml")
        );
        assert_eq!(
            resolve_agent_config_path_with_env(find_agent("claude").unwrap(), &home, &custom_env),
            claude_dir.join(".claude.json")
        );
        assert_eq!(
            resolve_agent_config_path_with_env(find_agent("gemini").unwrap(), &home, &custom_env),
            gemini_home.join("settings.json")
        );
        std::fs::create_dir_all(gemini_home.join(".gemini")).unwrap();
        assert_eq!(
            resolve_agent_config_path_with_env(find_agent("gemini").unwrap(), &home, &custom_env),
            gemini_home.join(".gemini/settings.json")
        );
        assert_eq!(
            resolve_agent_config_path_with_env(find_agent("kiro").unwrap(), &home, &custom_env),
            kiro_home.join("settings/mcp.json")
        );
        assert_eq!(
            resolve_agent_config_path_with_env(find_agent("qwen").unwrap(), &home, &custom_env),
            qwen_home.join("settings.json")
        );
        assert_eq!(
            resolve_agent_config_path_with_env(
                find_agent("copilot-cli").unwrap(),
                &home,
                &custom_env
            ),
            copilot_home.join("mcp-config.json")
        );
    }

    #[test]
    fn test_agent_detection_avoids_false_positives_on_empty_home() {
        let dir = TempDir::new().unwrap();
        let empty_env = SetupEnv::empty();
        std::fs::create_dir_all(dir.path().join(".config")).unwrap();
        assert!(detect_agents_with_env(dir.path(), &empty_env).is_empty());

        std::fs::create_dir_all(dir.path().join(".claude")).unwrap();
        std::fs::create_dir_all(dir.path().join(".config/opencode")).unwrap();
        let detected_ids: Vec<&str> = detect_agents_with_env(dir.path(), &empty_env)
            .iter()
            .map(|a| a.id)
            .collect();
        assert_eq!(detected_ids, vec!["claude", "opencode"]);
    }

    #[test]
    fn test_path_cli_detection_fallback() {
        let dir = TempDir::new().unwrap();
        let home = dir.path().join("home");
        let bin_dir = dir.path().join("bin");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&bin_dir).unwrap();

        for name in ["agy", "kiro", "qwen", "copilot", "zcode"] {
            #[cfg(windows)]
            let bin_path = bin_dir.join(format!("{name}.exe"));
            #[cfg(not(windows))]
            let bin_path = bin_dir.join(name);
            std::fs::write(&bin_path, "#!/bin/sh\nexit 0\n").unwrap();
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let mut perms = std::fs::metadata(&bin_path).unwrap().permissions();
                perms.set_mode(0o755);
                std::fs::set_permissions(&bin_path, perms).unwrap();
            }
        }

        let env = SetupEnv {
            path_dirs: vec![bin_dir],
            ..SetupEnv::empty()
        };
        let detected_ids: Vec<&str> = detect_agents_with_env(&home, &env)
            .iter()
            .map(|a| a.id)
            .collect();
        assert_eq!(
            detected_ids,
            vec!["antigravity-cli", "kiro", "qwen", "copilot-cli", "zcode"]
        );
    }
}
