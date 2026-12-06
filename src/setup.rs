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
}

pub const AGENT_TARGETS: [AgentTarget; 12] = [
    AgentTarget {
        id: "claude",
        display_name: "Claude Code",
        config_rel_path: ".claude.json",
        format: ConfigFormat::Json,
        root_key: "mcpServers",
    },
    AgentTarget {
        id: "codex",
        display_name: "Codex",
        config_rel_path: ".codex/config.toml",
        format: ConfigFormat::Toml,
        root_key: "mcp_servers",
    },
    AgentTarget {
        id: "opencode",
        display_name: "OpenCode",
        config_rel_path: ".config/opencode/opencode.json",
        format: ConfigFormat::Json,
        root_key: "mcp",
    },
    AgentTarget {
        id: "antigravity",
        display_name: "Antigravity",
        config_rel_path: ".gemini/antigravity/mcp_config.json",
        format: ConfigFormat::Json,
        root_key: "mcpServers",
    },
    AgentTarget {
        id: "gemini",
        display_name: "Gemini CLI",
        config_rel_path: ".gemini/settings.json",
        format: ConfigFormat::Json,
        root_key: "mcpServers",
    },
    AgentTarget {
        id: "cursor",
        display_name: "Cursor",
        config_rel_path: ".cursor/mcp.json",
        format: ConfigFormat::Json,
        root_key: "mcpServers",
    },
    AgentTarget {
        id: "vscode",
        display_name: "VS Code",
        config_rel_path: ".config/Code/User/mcp.json",
        format: ConfigFormat::Json,
        root_key: "servers",
    },
    AgentTarget {
        id: "cline",
        display_name: "Cline",
        config_rel_path: ".config/Code/User/globalStorage/saoudrizwan.claude-dev/settings/cline_mcp_settings.json",
        format: ConfigFormat::Json,
        root_key: "mcpServers",
    },
    AgentTarget {
        id: "windsurf",
        display_name: "Windsurf",
        config_rel_path: ".codeium/windsurf/mcp_config.json",
        format: ConfigFormat::Json,
        root_key: "mcpServers",
    },
    AgentTarget {
        id: "zed",
        display_name: "Zed",
        config_rel_path: ".config/zed/settings.json",
        format: ConfigFormat::Json,
        root_key: "context_servers",
    },
    AgentTarget {
        id: "pi",
        display_name: "Pi",
        config_rel_path: ".pi/agent/mcp.json",
        format: ConfigFormat::Json,
        root_key: "mcpServers",
    },
    AgentTarget {
        id: "omp",
        display_name: "OMP",
        config_rel_path: ".omp/mcp.json",
        format: ConfigFormat::Json,
        root_key: "mcpServers",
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

pub fn known_agents() -> &'static [AgentTarget] {
    &AGENT_TARGETS
}

pub fn find_agent(id: &str) -> Option<&'static AgentTarget> {
    let needle = id.trim().to_ascii_lowercase();
    AGENT_TARGETS.iter().find(|target| target.id == needle)
}

pub fn resolve_agent_config_path(target: &AgentTarget, home_dir: &Path) -> PathBuf {
    home_dir.join(target.config_rel_path)
}

pub fn is_agent_detected(target: &AgentTarget, home_dir: &Path) -> bool {
    let cfg_path = resolve_agent_config_path(target, home_dir);
    if cfg_path.exists() {
        return true;
    }
    if target.id == "claude" {
        return home_dir.join(".claude").is_dir();
    }
    if let Some(parent) = cfg_path.parent() {
        if parent != home_dir && parent != home_dir.join(".config") && parent.is_dir() {
            return true;
        }
    }
    false
}

pub fn detect_agents(home_dir: &Path) -> Vec<&'static AgentTarget> {
    AGENT_TARGETS
        .iter()
        .filter(|target| is_agent_detected(target, home_dir))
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

fn transform_json_config(
    target: &AgentTarget,
    config_path: &Path,
    original_text: Option<&str>,
    binary_path: &Path,
    uninstall: bool,
) -> Result<(SetupActionStatus, Option<String>)> {
    let mut root: JsonValue = match original_text {
        Some(raw) => serde_json::from_str(raw).map_err(|e| {
            McpError::Config(format!("malformed JSON in {}: {e}", config_path.display()))
        })?,
        None => JsonValue::Object(JsonMap::new()),
    };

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
        let mut serialized = serde_json::to_string_pretty(&root).map_err(|e| {
            McpError::Config(format!(
                "failed to serialize JSON for {}: {e}",
                config_path.display()
            ))
        })?;
        serialized.push('\n');
        return Ok((SetupActionStatus::Removed, Some(serialized)));
    }

    let existed_file = original_text.is_some();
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

    let mut serialized = serde_json::to_string_pretty(&root).map_err(|e| {
        McpError::Config(format!(
            "failed to serialize JSON for {}: {e}",
            config_path.display()
        ))
    })?;
    serialized.push('\n');

    let status = if existed_file || had_entry {
        SetupActionStatus::Updated
    } else {
        SetupActionStatus::Created
    };
    Ok((status, Some(serialized)))
}

fn transform_toml_config(
    target: &AgentTarget,
    config_path: &Path,
    original_text: Option<&str>,
    binary_path: &Path,
    uninstall: bool,
) -> Result<(SetupActionStatus, Option<String>)> {
    let mut root: toml::Table = match original_text {
        Some(raw) => raw.parse::<toml::Table>().map_err(|e| {
            McpError::Config(format!("malformed TOML in {}: {e}", config_path.display()))
        })?,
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

    #[test]
    fn test_known_agents_contains_all_twelve_targets() {
        let agents = known_agents();
        assert_eq!(agents.len(), 12);
        for id in [
            "claude",
            "codex",
            "opencode",
            "antigravity",
            "gemini",
            "cursor",
            "vscode",
            "cline",
            "windsurf",
            "zed",
            "pi",
            "omp",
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
    fn test_opencode_vscode_and_zed_schemas() {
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
    }

    #[test]
    fn test_agent_detection_avoids_false_positives_on_empty_home() {
        let dir = TempDir::new().unwrap();
        std::fs::create_dir_all(dir.path().join(".config")).unwrap();
        assert!(detect_agents(dir.path()).is_empty());

        std::fs::create_dir_all(dir.path().join(".claude")).unwrap();
        std::fs::create_dir_all(dir.path().join(".config/opencode")).unwrap();
        let detected_ids: Vec<&str> = detect_agents(dir.path()).iter().map(|a| a.id).collect();
        assert_eq!(detected_ids, vec!["claude", "opencode"]);
    }
}
