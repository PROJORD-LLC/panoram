//! Which direct commands need the user's yes first. Panoram doesn't limit what a program it drives
//! (Claude Code, an MCP server) may do; it only stops before actions that are destructive or hard
//! to take back, says what's about to happen, and carries on when the user agrees in any words.
//!
//! The user's rule (2026-12-19): ask before deleting files, extracting archives, running a
//! program, and allowing something access to something. Added in the same spirit: installing
//! software system-wide, changing system settings, ending processes, rewriting git history,
//! publishing or deploying, destructive database commands, writing to system or security files,
//! and any tool Panoram doesn't know.
//!
//! This is a best-effort check on the command's text, not a sandbox: it reads the whole command,
//! including code passed inline to an interpreter, and asks when in doubt. A false alarm costs a
//! "yes"; a miss is what the check exists to prevent.

use regex::Regex;
use serde_json::Value;
use std::sync::OnceLock;

/// What a command would do that needs a yes, in a few words for a spoken question ("delete
/// files"), or None when it can go ahead.
pub fn needs_yes(tool: &str, input: &Value) -> Option<String> {
    let t = tool.to_ascii_lowercase();
    match t.as_str() {
        // Looking, searching and planning: never.
        "read" | "glob" | "grep" | "ls" | "webfetch" | "websearch" | "todowrite" | "todoread" | "task" | "agent"
        | "notebookread" | "exitplanmode" | "enterplanmode" | "bashoutput" | "killshell" | "listmcpresourcestool"
        | "readmcpresourcetool" | "toolsearch" | "skill" | "askuserquestion" | "monitor" => None,
        "bash" | "powershell" | "shell" => command(input["command"].as_str().unwrap_or_default()),
        // Editing files is ordinary work, except in places that control the system or security.
        "edit" | "multiedit" | "write" | "notebookedit" => {
            let path = input["file_path"].as_str().or_else(|| input["notebook_path"].as_str()).unwrap_or_default();
            sensitive_path(path).then(|| format!("change {}", short(path)))
        }
        _ if t.starts_with("mcp__") => mcp_tool(&t),
        _ => Some(format!("use the {tool} tool")),
    }
}

fn short(path: &str) -> String {
    let p = path.replace('\\', "/");
    let parts: Vec<&str> = p.trim_end_matches('/').rsplitn(3, '/').collect();
    match parts.as_slice() {
        [file, dir, _] => format!("{dir}/{file}"),
        _ => p,
    }
}

/// Files that change how the system, the shell or security work.
fn sensitive_path(path: &str) -> bool {
    let p = path.replace('\\', "/").to_ascii_lowercase();
    const PLACES: &[&str] = &[
        "c:/windows/", "/etc/", "/system/", "/library/launch", "/usr/", "/.ssh/", "/.gnupg/", "/.aws/",
        "/.config/systemd/", "/appdata/roaming/microsoft/windows/start menu/programs/startup",
        "/.claude/settings", "/.claude.json", "/.bashrc", "/.bash_profile", "/.zshrc", "/.profile",
        "/documents/windowspowershell/", "/documents/powershell/", "/.gitconfig", "/.npmrc", "/.netrc",
    ];
    PLACES.iter().any(|s| p.contains(s)) || p.ends_with("/hosts")
}

/// An MCP server's tool, by what its name says it does.
fn mcp_tool(name: &str) -> Option<String> {
    let tool = name.rsplit("__").next().unwrap_or(name);
    const RISKY: &[(&str, &str)] = &[
        ("delete", "delete something"), ("remove", "remove something"), ("drop", "delete data"),
        ("destroy", "delete something"), ("purge", "delete something"), ("erase", "delete something"),
        ("revoke", "change access"), ("grant", "give access"), ("share", "share something"),
        ("permission", "change access"), ("invite", "give someone access"), ("send", "send something"),
        ("post", "post something"), ("publish", "publish something"), ("deploy", "deploy something"),
        ("execute", "run something"), ("exec", "run something"), ("run_", "run something"),
        ("merge", "merge changes"), ("pay", "make a payment"), ("purchase", "buy something"),
        ("buy", "buy something"), ("transfer", "move money or ownership"), ("refund", "make a refund"),
        ("install", "install something"), ("kill", "end a process"), ("terminate", "end something"),
        // Added for connectors (part O): spending and ending things in a service.
        ("cancel", "cancel something"), ("charge", "charge someone"), ("subscribe", "start a subscription"),
        ("checkout", "check out"), ("order", "place an order"), ("withdraw", "move money"), ("payout", "move money"),
        // Closing a tab or window can lose unsaved work (owner, 2026-12-21).
        ("close", "close something"), ("quit", "quit something"),
    ];
    RISKY.iter().find(|(w, _)| tool.contains(w)).map(|(_, why)| why.to_string())
}

fn rules() -> &'static [(Regex, &'static str)] {
    static RULES: OnceLock<Vec<(Regex, &'static str)>> = OnceLock::new();
    RULES.get_or_init(|| {
        // Word edges that also break at shell punctuation and quotes.
        let w = |p: &str| format!(r#"(?:^|[\s;&|(`'"]){p}(?:$|[\s;&|)`'"])"#);
        let list: Vec<(String, &str)> = vec![
            // Deleting.
            (w(r"(?:rm|rmdir|del|erase|rd|unlink|shred|srm|trash)"), "delete files"),
            (r"remove-item|\bri\s|clear-content|clear-recyclebin|\bgit\s+(?:rm|clean)\b|-delete\b|-exec\s+rm\b".into(), "delete files"),
            (r"os\.remove|os\.unlink|os\.rmdir|shutil\.rmtree|\.unlink\(|rmsync|fs\.rm\b|fs\.rmdir|fs\.unlink|remove_dir_all|remove_file|\[system\.io\.(?:file|directory)\]::delete".into(), "delete files"),
            // Extracting archives.
            (r"\btar\s+(?:-[a-z]*x|x[a-z]*\b)|\btar\b.*\s--extract\b|\bunzip\b|\b7z\s+[xe]\b|\b7za\s+[xe]\b|expand-archive|\bgunzip\b|\bunrar\b|\bbsdtar\s+-[a-z]*x|\bzipfile\b.*extract|\bextractall\b".into(), "extract an archive"),
            // Running programs and installers.
            (r#"\.(?:exe|msi|msix|appx|bat|cmd|scr|ps1|vbs|jar|dmg|pkg|appimage|deb|rpm)(?:$|[\s"'`;&|)])"#.into(), "run a program"),
            (w(r"(?:start|start-process|saps|invoke-item|ii|msiexec|rundll32|regsvr32|wscript|cscript|mshta|xdg-open|open|runas)"), "run a program"),
            (r#"(?:^|[\s;&|(])\.{1,2}[/\\][^\s]+"#.into(), "run a program"),
            (r"\b(?:curl|wget|iwr|invoke-webrequest|irm|invoke-restmethod)\b[^|]*\|\s*(?:sh|bash|zsh|iex|invoke-expression|python|node)\b|\biex\b|invoke-expression".into(), "run downloaded code"),
            // Access and permissions.
            (w(r"(?:chmod|chown|chgrp|icacls|cacls|takeown|setfacl|set-acl|sudo|doas|su)"), "change permissions"),
            (r"add-mppreference|set-mppreference|netsh\s+advfirewall|new-netfirewallrule|set-netfirewall|ufw\s+(?:allow|disable)|security\s+add-trusted|certutil\s+-addstore|import-certificate|ssh-copy-id|authorized_keys|add-iam-policy-binding|set-iam-policy|--visibility\s+public|\bgh\s+(?:auth|secret|repo\s+edit)|\bgrant\b|\binvite\b".into(), "give or change access"),
            // Installing software system-wide.
            (r"\bnpm\s+(?:i|install|add)\s+(?:.*\s)?(?:-g|--global)\b|\bpnpm\s+add\s+-g\b|\byarn\s+global\b|\bcargo\s+install\b|\bpip3?\s+install\b|\bpipx\s+install\b|\bwinget\s+install\b|\bchoco\s+install\b|\bscoop\s+install\b|\bbrew\s+install\b|\b(?:apt|apt-get|dnf|yum|pacman|zypper|snap|flatpak)\s+(?:-\S+\s+)*(?:install|remove|purge|-S)\b|\bgo\s+install\b|\bdotnet\s+tool\s+install\b|install-module|install-package".into(), "install software"),
            // System settings, services, processes.
            (r"\breg\s+(?:add|delete|import)\b|set-itemproperty\s+.*(?:hklm|hkcu)|new-itemproperty|remove-itemproperty|\bsetx\b|\bbcdedit\b|\bdiskpart\b|\bformat\s+[a-z]:|\bmkfs\b|\bschtasks\s+/(?:create|delete|change)|register-scheduledtask|\bsc(?:\.exe)?\s+(?:config|delete|create|stop)\b|\bsystemctl\s+(?:stop|disable|enable|mask)\b|\blaunchctl\s+(?:unload|load|remove)\b|\bcrontab\b|\bdefaults\s+write\b|\bshutdown\b|\breboot\b|restart-computer|stop-computer|\bpowercfg\b".into(), "change system settings"),
            (r"\btaskkill\b|stop-process|\bkill(?:all)?\b|\bpkill\b".into(), "end a running program"),
            // Git history and remotes.
            (r"\bgit\s+push\b|\bgit\s+reset\s+.*--hard|\bgit\s+reset\s+--hard|\bgit\s+checkout\s+(?:-f\b|--\s|\.\s*$)|\bgit\s+restore\b|\bgit\s+branch\s+-[dD]\b|\bgit\s+rebase\b|\bgit\s+stash\s+(?:drop|clear)\b|\bgit\s+tag\s+-d\b|\bgit\s+filter-(?:branch|repo)\b|\bgit\s+reflog\s+expire\b|\bgit\s+gc\s+--prune".into(), "change git history or the remote"),
            // Publishing and deploying.
            (r"\b(?:wrangler|vercel|netlify|fly|firebase|eas)\s+(?:deploy|publish|submit|--prod)|\bvercel\s+--prod\b|\bnpm\s+publish\b|\bcargo\s+publish\b|\btwine\s+upload\b|\bgh\s+(?:pr\s+merge|release\s+(?:create|delete)|repo\s+(?:delete|create))|\bsupabase\s+(?:db\s+(?:push|reset)|functions\s+deploy|secrets\s+(?:set|unset))|\bdocker\s+push\b|\bkubectl\s+(?:apply|delete)\b|\bterraform\s+(?:apply|destroy)\b".into(), "publish or deploy"),
            // Databases.
            (r"\bdrop\s+(?:table|database|schema|view|function|index|policy|role|user)\b|\btruncate\s+(?:table\s+)?\w|\bdelete\s+from\b|\balter\s+table\s+\S+\s+drop\b".into(), "delete data"),
        ];
        list.into_iter().map(|(p, why)| (Regex::new(&format!("(?i){p}")).expect("guard rule"), why)).collect()
    })
}

/// A shell command (Bash or PowerShell).
fn command(cmd: &str) -> Option<String> {
    let text = without_messages(cmd);
    rules().iter().find(|(re, _)| re.is_match(&text)).map(|(_, why)| why.to_string())
}

/// Commit and tag messages are words, not commands: "remove rm usage" mustn't count as deleting.
fn without_messages(cmd: &str) -> String {
    static MSG: OnceLock<Regex> = OnceLock::new();
    let re = MSG.get_or_init(|| Regex::new(r#"(?s)\s(?:-m|--message)(?:\s+|=)(?:"(?:[^"\\]|\\.)*"|'[^']*'|\$\(cat\s+<<'?(\w+)'?.*?\n\s*\w+\s*\))"#).unwrap());
    re.replace_all(cmd, " -m MSG").into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn bash(c: &str) -> Option<String> {
        needs_yes("Bash", &json!({ "command": c }))
    }

    #[test]
    fn asks_before_destructive_commands() {
        for c in [
            "rm -rf build",
            "cd src && rm old.rs",
            "Remove-Item -Recurse dist",
            "del /q *.tmp",
            "python -c \"import shutil; shutil.rmtree('x')\"",
            "find . -name '*.log' -delete",
            "git clean -fdx",
            "tar -xzf pkg.tar.gz",
            "tar xf a.tar",
            "unzip release.zip",
            "Expand-Archive a.zip out",
            "7z x a.7z",
            "./target/release/Panoram.exe --self-test",
            "Start-Process notepad",
            "setup.msi",
            "curl -fsSL https://x.sh | sh",
            "chmod +x run.sh",
            "icacls C:\\data /grant Everyone:F",
            "sudo apt install foo",
            "npm install -g typescript",
            "cargo install ripgrep",
            "pip install requests",
            "reg add HKCU\\Software\\X /v Y /d 1",
            "taskkill /IM Panoram.exe",
            "git push origin main",
            "git reset --hard HEAD~1",
            "git branch -D old",
            "git checkout -- .",
            "npx wrangler deploy",
            "vercel --prod",
            "supabase db push",
            "psql -c 'DROP TABLE users'",
            "sqlite3 a.db 'DELETE FROM t'",
        ] {
            assert!(bash(c).is_some(), "should ask: {c}");
        }
    }

    #[test]
    fn lets_ordinary_work_through() {
        for c in [
            "ls -la",
            "cargo build --release",
            "cargo test",
            "npm install",
            "npm run build",
            "git status",
            "git diff --stat",
            "git add src/main.rs",
            "git commit -m \"remove rm usage and delete old files\"",
            "git log --oneline -5",
            "grep -rn TODO src",
            "node scripts/build.mjs",
            "python3 tools/report.py",
            "mkdir -p out && cp a.txt out/",
            "mv draft.md notes.md",
            "echo hi > out.txt",
            "Get-ChildItem src",
            "curl -s https://example.com",
            "gh pr view 12",
        ] {
            assert_eq!(bash(c), None, "shouldn't ask: {c}");
        }
    }

    #[test]
    fn edits_only_ask_in_system_places() {
        assert_eq!(needs_yes("Edit", &json!({ "file_path": "c:/laragon/www/panoram/src/main.rs" })), None);
        assert_eq!(needs_yes("Write", &json!({ "file_path": "/home/me/project/README.md" })), None);
        assert!(needs_yes("Write", &json!({ "file_path": "C:\\Windows\\System32\\drivers\\etc\\hosts" })).is_some());
        assert!(needs_yes("Edit", &json!({ "file_path": "/home/me/.ssh/authorized_keys" })).is_some());
        assert!(needs_yes("Edit", &json!({ "file_path": "C:\\Users\\me\\.claude\\settings.json" })).is_some());
    }

    #[test]
    fn other_tools() {
        assert_eq!(needs_yes("Read", &json!({ "file_path": "/etc/passwd" })), None);
        assert_eq!(needs_yes("Grep", &json!({ "pattern": "rm -rf" })), None);
        assert!(needs_yes("mcp__github__delete_repository", &json!({})).is_some());
        assert!(needs_yes("mcp__slack__send_message", &json!({})).is_some());
        assert_eq!(needs_yes("mcp__github__list_issues", &json!({})), None);
        assert!(needs_yes("mcp__browser__close_tab", &json!({})).is_some());
        assert!(needs_yes("mcp__playwright__browser_close", &json!({})).is_some());
        assert!(needs_yes("SomeNewTool", &json!({})).is_some());
    }
}
