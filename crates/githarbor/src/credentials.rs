//! Host-scoped CLI credential discovery for `gh`, `glab`, `tea`, and `src`.
//!
//! Reads standard CLI configuration files strictly keyed by hostname so tokens are
//! never leaked across hosts:
//! - GitHub CLI (`gh`): `$GH_CONFIG_DIR/hosts.yml` or `$XDG_CONFIG_HOME/gh/hosts.yml` or `~/.config/gh/hosts.yml`
//!   (a login kept in the system keyring has no token there; `gh auth token` is asked for it)
//! - GitLab CLI (`glab`): `$GLAB_CONFIG_DIR/config.yml` or `$XDG_CONFIG_HOME/glab-cli/config.yml` or `~/.config/glab-cli/config.yml`
//! - Gitea/Forgejo CLI (`tea`): `$TEA_CONFIG_DIR/config.yml` or `$XDG_CONFIG_HOME/tea/config.yml` or `~/.config/tea/config.yml`
//! - TanStack Source CLI (`src`): `$XDG_CONFIG_HOME/src/hosts.json` or `~/.config/src/hosts.json`

use std::collections::HashMap;
use std::io::BufRead as _;
#[cfg(test)]
use std::path::Path;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use secrecy::{ExposeSecret, SecretString};
use url::Url;

use crate::model::ForgeKind;

/// How long `gh` may take to hand over a token before it is given up on.
const GH_TIMEOUT: Duration = Duration::from_secs(5);
/// How long a token from `gh` is reused before `gh` is asked again.
const GH_TOKEN_TTL: Duration = Duration::from_secs(5 * 60);
/// How long a refusal from `gh` is remembered.
const GH_MISSING_TTL: Duration = Duration::from_secs(10);

/// Discover an API token for `(forge, host)` from the corresponding CLI tool's local
/// configuration file (`gh`, `glab`, `tea`, or `src`), strictly matching `host`.
///
/// For a `gh` login on `host` whose token is in the system keyring, `gh auth token` is run.
pub fn discover_cli_token(forge: ForgeKind, host: &str) -> Option<SecretString> {
    let target_host = normalize_host(host);
    if target_host.is_empty() {
        return None;
    }

    for path in candidate_config_paths(forge) {
        let Ok(content) = std::fs::read_to_string(&path) else {
            continue;
        };
        if let Some(token) = parse_cli_config(forge, &content, &target_host) {
            return Some(SecretString::from(token));
        }
        if forge == ForgeKind::GitHub && gh_knows_host(&content, &target_host) {
            return cached_gh_token(&target_host);
        }
    }
    None
}

/// Whether `gh` has a login for `host`, wherever it keeps the token.
fn gh_knows_host(hosts_yml: &str, host: &str) -> bool {
    hosts_yml
        .lines()
        .filter_map(preprocess_yaml_line)
        .filter(|(indent, _)| *indent == 0)
        .filter_map(|(_, line)| split_yaml_kv(line))
        .any(|(key, _)| host_from_url_or_host(&key).as_deref() == Some(host))
}

/// [`gh_auth_token`] behind a short-lived cache, since clients are often opened per call.
fn cached_gh_token(host: &str) -> Option<SecretString> {
    type Answers = HashMap<String, (Instant, Option<SecretString>)>;
    static CACHE: Mutex<Option<Answers>> = Mutex::new(None);

    let lock = || {
        CACHE
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    };
    if let Some((read_at, token)) = lock().get_or_insert_default().get(host) {
        let ttl = if token.is_some() {
            GH_TOKEN_TTL
        } else {
            GH_MISSING_TTL
        };
        if read_at.elapsed() < ttl {
            return token.clone();
        }
    }
    // Not locked while `gh` runs: a keyring that hangs for one host must not block the others.
    let token = gh_auth_token(Command::new("gh"), host, GH_TIMEOUT);
    lock()
        .get_or_insert_default()
        .insert(host.to_string(), (Instant::now(), token.clone()));
    token
}

/// Ask `gh` for the token of its active login on `host`.
fn gh_auth_token(mut gh: Command, host: &str, timeout: Duration) -> Option<SecretString> {
    gh.args(["auth", "token", "--hostname", host])
        // `gh` prefers these over its own login, and answers any host but github.com with the
        // enterprise ones. Environment tokens are `resolve_token`'s business.
        .env_remove("GH_TOKEN")
        .env_remove("GITHUB_TOKEN")
        .env_remove("GH_ENTERPRISE_TOKEN")
        .env_remove("GITHUB_ENTERPRISE_TOKEN")
        .env_remove("GH_DEBUG")
        .env("GH_PROMPT_DISABLED", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        gh.creation_flags(CREATE_NO_WINDOW);
    }

    let deadline = Instant::now() + timeout;
    let mut child = gh.spawn().ok()?;
    let stdout = child.stdout.take()?;
    // Read on a thread and only one line: a locked keyring can block on a dialog nobody sees, and
    // a daemon started by `gh` can keep the pipe open after `gh` has ended.
    let (sender, receiver) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut line = String::new();
        let read = std::io::BufReader::new(stdout).read_line(&mut line);
        let _ = sender.send(read.map(|_| SecretString::from(line.trim().to_string())));
    });
    let token = receiver.recv_timeout(timeout).ok().and_then(Result::ok);
    let succeeded = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status.success(),
            Ok(None) if token.is_some() && Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(2));
            }
            Ok(None) | Err(_) => {
                tracing::debug!(host, "`gh auth token` did not answer in time");
                let _ = child.kill();
                let _ = child.wait();
                break false;
            }
        }
    };
    token.filter(|token| succeeded && !token.expose_secret().is_empty())
}

/// Parse a CLI config file's contents for a token matching `(forge, host)`.
pub(crate) fn parse_cli_config(forge: ForgeKind, content: &str, host: &str) -> Option<String> {
    let target = normalize_host(host);
    if target.is_empty() {
        return None;
    }
    match forge {
        ForgeKind::GitHub => parse_gh_hosts_yml(content, &target),
        ForgeKind::GitLab => parse_glab_config_yml(content, &target),
        ForgeKind::Gitea => parse_tea_config_yml(content, &target),
        ForgeKind::Gitly | ForgeKind::GitCafe | ForgeKind::AzureDevOps => None,
        ForgeKind::CursorOrigin => None,
        ForgeKind::TanStackSource => parse_src_hosts_json(content, &target),
        ForgeKind::Bitbucket => None,
    }
}

fn normalize_host(raw: &str) -> String {
    let trimmed = raw.trim().trim_end_matches('/').to_ascii_lowercase();
    match trimmed.as_str() {
        "www.github.com" => "github.com".to_string(),
        "www.gitlab.com" => "gitlab.com".to_string(),
        "www.codeberg.org" => "codeberg.org".to_string(),
        _ => trimmed,
    }
}

fn host_from_url_or_host(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.contains("://") {
        let parsed = Url::parse(trimmed).ok()?;
        return parsed.host_str().map(normalize_host);
    }
    // Strip optional path or port from bare hostname
    let before_path = trimmed.split('/').next().unwrap_or(trimmed);
    let host_only = before_path.split(':').next().unwrap_or(before_path);
    let normalized = normalize_host(host_only);
    (!normalized.is_empty()).then_some(normalized)
}

fn candidate_config_paths(forge: ForgeKind) -> Vec<PathBuf> {
    let mut paths = Vec::new();
    match forge {
        ForgeKind::GitHub => {
            if let Some(dir) = non_empty_env("GH_CONFIG_DIR") {
                paths.push(PathBuf::from(dir).join("hosts.yml"));
                return paths;
            }
            if let Some(xdg) = non_empty_env("XDG_CONFIG_HOME") {
                paths.push(PathBuf::from(xdg).join("gh").join("hosts.yml"));
            }
            if let Some(home) = home_dir() {
                paths.push(home.join(".config").join("gh").join("hosts.yml"));
            }
            if let Some(appdata) = non_empty_env("APPDATA") {
                paths.push(PathBuf::from(appdata).join("GitHub CLI").join("hosts.yml"));
            }
        }
        ForgeKind::GitLab => {
            if let Some(dir) = non_empty_env("GLAB_CONFIG_DIR") {
                paths.push(PathBuf::from(dir).join("config.yml"));
                return paths;
            }
            if let Some(xdg) = non_empty_env("XDG_CONFIG_HOME") {
                paths.push(PathBuf::from(xdg).join("glab-cli").join("config.yml"));
            }
            if let Some(home) = home_dir() {
                paths.push(home.join(".config").join("glab-cli").join("config.yml"));
            }
            if let Some(appdata) = non_empty_env("APPDATA") {
                paths.push(PathBuf::from(appdata).join("glab-cli").join("config.yml"));
            }
        }
        ForgeKind::Gitea => {
            if let Some(dir) = non_empty_env("TEA_CONFIG_DIR") {
                paths.push(PathBuf::from(dir).join("config.yml"));
                return paths;
            }
            if let Some(xdg) = non_empty_env("XDG_CONFIG_HOME") {
                paths.push(PathBuf::from(xdg).join("tea").join("config.yml"));
            }
            if let Some(home) = home_dir() {
                paths.push(home.join(".config").join("tea").join("config.yml"));
                #[cfg(target_os = "macos")]
                paths.push(
                    home.join("Library")
                        .join("Application Support")
                        .join("tea")
                        .join("config.yml"),
                );
            }
            if let Some(appdata) = non_empty_env("APPDATA") {
                paths.push(PathBuf::from(appdata).join("tea").join("config.yml"));
            }
        }
        ForgeKind::Gitly | ForgeKind::GitCafe | ForgeKind::AzureDevOps => {}
        ForgeKind::CursorOrigin => {}
        ForgeKind::TanStackSource => {
            if let Some(xdg) = non_empty_env("XDG_CONFIG_HOME") {
                paths.push(PathBuf::from(xdg).join("src").join("hosts.json"));
            } else if let Some(home) = home_dir() {
                paths.push(home.join(".config").join("src").join("hosts.json"));
            }
            if let Some(appdata) = non_empty_env("APPDATA") {
                paths.push(PathBuf::from(appdata).join("src").join("hosts.json"));
            }
        }
        ForgeKind::Bitbucket => {}
    }
    paths
}

/// The active account of `target_host` in the `hosts.json` of the `src` CLI:
/// `{ "<host>": { "user", "token", ... } }`.
fn parse_src_hosts_json(content: &str, target_host: &str) -> Option<String> {
    let hosts: serde_json::Map<String, serde_json::Value> = serde_json::from_str(content).ok()?;
    let (_, entry) = hosts
        .iter()
        .find(|(host, _)| normalize_host(host) == target_host)?;
    let token = entry.get("token")?.as_str()?.trim();
    (!token.is_empty()).then(|| token.to_string())
}

fn non_empty_env(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|v| !v.trim().is_empty())
}

fn home_dir() -> Option<PathBuf> {
    non_empty_env("HOME")
        .or_else(|| non_empty_env("USERPROFILE"))
        .map(PathBuf::from)
}

/// Strip YAML comments outside quotes, returning the line's indent width and trimmed content.
fn preprocess_yaml_line(raw: &str) -> Option<(usize, &str)> {
    let line = raw.trim_end_matches('\r');
    let indent = line.bytes().take_while(|&b| b == b' ').count();
    let rest = &line[indent..];
    if rest.is_empty() || rest.starts_with('#') || rest == "---" || rest == "..." {
        return None;
    }
    let stripped = strip_inline_comment(rest).trim_end();
    if stripped.is_empty() {
        return None;
    }
    Some((indent, stripped))
}

fn strip_inline_comment(s: &str) -> &str {
    let mut in_single = false;
    let mut in_double = false;
    let mut prev_escape = false;
    let bytes = s.as_bytes();
    for (i, &b) in bytes.iter().enumerate() {
        if prev_escape {
            prev_escape = false;
            continue;
        }
        if in_double && b == b'\\' {
            prev_escape = true;
            continue;
        }
        if !in_double && b == b'\'' {
            in_single = !in_single;
            continue;
        }
        if !in_single && b == b'"' {
            in_double = !in_double;
            continue;
        }
        if !in_single && !in_double && b == b'#' && (i == 0 || bytes[i - 1].is_ascii_whitespace()) {
            return &s[..i];
        }
    }
    s
}

/// Split a `key: value` YAML mapping line into `(unquoted_key, optional_unquoted_value)`.
fn split_yaml_kv(line: &str) -> Option<(String, Option<String>)> {
    let mut in_single = false;
    let mut in_double = false;
    let mut colon_idx = None;
    let bytes = line.as_bytes();
    for (i, &b) in bytes.iter().enumerate() {
        if !in_double && b == b'\'' {
            in_single = !in_single;
        } else if !in_single && b == b'"' {
            in_double = !in_double;
        } else if !in_single
            && !in_double
            && b == b':'
            && (i + 1 == bytes.len() || bytes[i + 1].is_ascii_whitespace())
        {
            colon_idx = Some(i);
            break;
        }
    }
    let idx = colon_idx?;
    let key = unquote_yaml(line[..idx].trim())?;
    let raw_val = line[idx + 1..].trim();
    let val = if raw_val.is_empty() {
        None
    } else {
        unquote_yaml(raw_val)
    };
    Some((key, val))
}

fn unquote_yaml(raw: &str) -> Option<String> {
    let s = raw.trim();
    if s.is_empty() {
        return None;
    }
    if s.len() >= 2 && s.starts_with('"') && s.ends_with('"') {
        let inner = &s[1..s.len() - 1];
        let mut out = String::with_capacity(inner.len());
        let mut chars = inner.chars();
        while let Some(c) = chars.next() {
            if c == '\\' {
                match chars.next() {
                    Some('n') => out.push('\n'),
                    Some('r') => out.push('\r'),
                    Some('t') => out.push('\t'),
                    Some('"') => out.push('"'),
                    Some('\\') => out.push('\\'),
                    Some(other) => {
                        out.push('\\');
                        out.push(other);
                    }
                    None => out.push('\\'),
                }
            } else {
                out.push(c);
            }
        }
        return (!out.trim().is_empty()).then_some(out);
    }
    if s.len() >= 2 && s.starts_with('\'') && s.ends_with('\'') {
        let inner = s[1..s.len() - 1].replace("''", "'");
        return (!inner.trim().is_empty()).then_some(inner);
    }
    if matches!(s, "~" | "null" | "NULL" | "Null" | "{}" | "[]") {
        return None;
    }
    Some(s.to_string())
}

/// Parse GitHub CLI `hosts.yml`:
/// ```yaml
/// github.com:
///     user: alice
///     oauth_token: gho_xxx
///     users:
///         alice:
///             oauth_token: gho_xxx
/// ```
fn parse_gh_hosts_yml(content: &str, target_host: &str) -> Option<String> {
    let mut in_target_host = false;
    let mut host_child_indent: Option<usize> = None;
    let mut in_users = false;
    let mut users_indent: Option<usize> = None;
    let mut current_user_entry: Option<String> = None;
    let mut user_entry_indent: Option<usize> = None;

    let mut direct_token: Option<String> = None;
    let mut active_user: Option<String> = None;
    let mut user_tokens: HashMap<String, String> = HashMap::new();

    for raw_line in content.lines() {
        let Some((indent, line)) = preprocess_yaml_line(raw_line) else {
            continue;
        };

        if indent == 0 {
            if in_target_host {
                break;
            }
            if let Some((host_key, None)) = split_yaml_kv(line)
                && host_from_url_or_host(&host_key).as_deref() == Some(target_host)
            {
                in_target_host = true;
            }
            continue;
        }

        if !in_target_host {
            continue;
        }

        let child_indent = *host_child_indent.get_or_insert(indent);

        if indent == child_indent {
            in_users = false;
            users_indent = None;
            current_user_entry = None;
            user_entry_indent = None;

            if let Some((key, val)) = split_yaml_kv(line) {
                match key.as_str() {
                    "oauth_token" => {
                        if let Some(t) = val {
                            direct_token = Some(t);
                        }
                    }
                    "user" => {
                        active_user = val;
                    }
                    "users" => {
                        in_users = true;
                    }
                    _ => {}
                }
            }
            continue;
        }

        if in_users && indent > child_indent {
            let u_indent = *users_indent.get_or_insert(indent);
            if indent == u_indent {
                current_user_entry = split_yaml_kv(line).map(|(k, _)| k);
                user_entry_indent = None;
            } else if indent > u_indent
                && let Some(ref uname) = current_user_entry
            {
                let field_indent = *user_entry_indent.get_or_insert(indent);
                if indent == field_indent
                    && let Some((key, Some(val))) = split_yaml_kv(line)
                    && key == "oauth_token"
                {
                    user_tokens.insert(uname.clone(), val);
                }
            }
        }
    }

    if let Some(token) = direct_token {
        return Some(token);
    }
    if let Some(ref user) = active_user {
        // Without a token here, the active login's token is in the keyring. Another user's must not
        // stand in for it.
        return user_tokens.get(user).cloned();
    }
    if user_tokens.len() == 1 {
        return user_tokens.into_values().next();
    }
    None
}

/// Parse GitLab CLI (`glab-cli/config.yml`):
/// ```yaml
/// hosts:
///     gitlab.com:
///         token: glpat-xxx
///         api_host: gitlab.com
/// ```
fn parse_glab_config_yml(content: &str, target_host: &str) -> Option<String> {
    let mut in_hosts = false;
    let mut host_entry_indent: Option<usize> = None;
    let mut current_host_key: Option<String> = None;
    let mut current_api_host: Option<String> = None;
    let mut current_token: Option<String> = None;

    let check_match = |host_key: &Option<String>,
                       api_host: &Option<String>,
                       token: &Option<String>|
     -> Option<String> {
        let tok = token.as_ref()?;
        let key_matches = host_key
            .as_deref()
            .and_then(host_from_url_or_host)
            .as_deref()
            == Some(target_host);
        let api_matches = api_host
            .as_deref()
            .and_then(host_from_url_or_host)
            .as_deref()
            == Some(target_host);
        (key_matches || api_matches).then(|| tok.clone())
    };

    for raw_line in content.lines() {
        let Some((indent, line)) = preprocess_yaml_line(raw_line) else {
            continue;
        };

        if indent == 0 {
            if in_hosts {
                if let Some(tok) = check_match(&current_host_key, &current_api_host, &current_token)
                {
                    return Some(tok);
                }
                in_hosts = false;
                host_entry_indent = None;
                current_host_key = None;
                current_api_host = None;
                current_token = None;
            }
            if let Some((key, None)) = split_yaml_kv(line)
                && key == "hosts"
            {
                in_hosts = true;
            }
            continue;
        }

        if !in_hosts {
            continue;
        }

        let entry_indent = *host_entry_indent.get_or_insert(indent);
        if indent == entry_indent {
            if let Some(tok) = check_match(&current_host_key, &current_api_host, &current_token) {
                return Some(tok);
            }
            current_host_key = split_yaml_kv(line).map(|(k, _)| k);
            current_api_host = None;
            current_token = None;
        } else if indent > entry_indent
            && current_host_key.is_some()
            && let Some((key, val)) = split_yaml_kv(line)
        {
            match key.as_str() {
                "token" => current_token = val,
                "api_host" => current_api_host = val,
                _ => {}
            }
        }
    }

    check_match(&current_host_key, &current_api_host, &current_token)
}

/// Parse Gitea / Forgejo CLI (`tea/config.yml`):
/// ```yaml
/// logins:
/// - name: codeberg
///   url: https://codeberg.org
///   token: abc123
///   default: true
/// ```
fn parse_tea_config_yml(content: &str, target_host: &str) -> Option<String> {
    #[derive(Default)]
    struct TeaLogin {
        url: Option<String>,
        token: Option<String>,
        is_default: bool,
    }

    let mut in_logins = false;
    let mut login_item_indent: Option<usize> = None;
    let mut logins: Vec<TeaLogin> = Vec::new();

    for raw_line in content.lines() {
        let Some((indent, line)) = preprocess_yaml_line(raw_line) else {
            continue;
        };

        if indent == 0 && !line.starts_with("- ") && line != "-" {
            if let Some((key, val)) = split_yaml_kv(line) {
                in_logins = key == "logins" && val.is_none();
                login_item_indent = None;
            } else {
                in_logins = false;
            }
            continue;
        }

        if !in_logins {
            continue;
        }

        let is_seq_item = line.starts_with("- ") || line == "-";
        let kv_part = if is_seq_item {
            let item_indent = *login_item_indent.get_or_insert(indent);
            if indent == item_indent {
                logins.push(TeaLogin::default());
                if let Some(after_dash) = line.strip_prefix("- ") {
                    after_dash.trim_start()
                } else {
                    continue;
                }
            } else {
                // Nested sequence item inside a login entry (e.g. scopes/mirrors) — ignore.
                continue;
            }
        } else {
            line
        };

        if let Some(cur) = logins.last_mut()
            && let Some((key, val)) = split_yaml_kv(kv_part)
        {
            match key.as_str() {
                "url" => cur.url = val,
                "token" => cur.token = val,
                "default" => {
                    cur.is_default = val
                        .as_deref()
                        .is_some_and(|v| v.eq_ignore_ascii_case("true"));
                }
                _ => {}
            }
        }
    }

    let mut first_match: Option<String> = None;
    for login in logins {
        let Some(token) = login.token else {
            continue;
        };
        let host_matches = login
            .url
            .as_deref()
            .and_then(host_from_url_or_host)
            .as_deref()
            == Some(target_host);
        if !host_matches {
            continue;
        }
        if login.is_default {
            return Some(token);
        }
        if first_match.is_none() {
            first_match = Some(token);
        }
    }
    first_match
}

/// Discover a CLI token from an explicit file path (primarily for tests).
#[cfg(test)]
pub(crate) fn discover_cli_token_from_file(
    forge: ForgeKind,
    host: &str,
    path: &Path,
) -> Option<SecretString> {
    let content = std::fs::read_to_string(path).ok()?;
    parse_cli_config(forge, &content, host).map(SecretString::from)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_src_hosts_json_strictly_by_host() {
        // The shape that `src auth login` writes.
        let json = r#"{
          "source.tanstack.com": {
            "user": "ana", "token": "tsp_active", "gitProtocol": "https", "source": "device",
            "users": { "bob": { "token": "tsp_other", "source": "token" } }
          },
          "localhost:5173": { "user": "dev", "token": "tsp_dev", "gitProtocol": "https" }
        }"#;
        let parse = |host: &str| parse_cli_config(ForgeKind::TanStackSource, json, host);
        assert_eq!(parse("source.tanstack.com").as_deref(), Some("tsp_active"));
        assert_eq!(parse("Source.TanStack.com").as_deref(), Some("tsp_active"));
        assert_eq!(parse("tanstack.com"), None);
        // A login is for one port.
        assert_eq!(parse("localhost:5173").as_deref(), Some("tsp_dev"));
        assert_eq!(parse("localhost"), None);
        assert_eq!(parse("source.tanstack.com:8443"), None);
        assert_eq!(parse(""), None);
        for damaged in ["", "[]", r#"{"source.tanstack.com": {"token": ""}}"#] {
            assert_eq!(
                parse_cli_config(ForgeKind::TanStackSource, damaged, "source.tanstack.com"),
                None
            );
        }
    }

    #[test]
    fn parses_gh_hosts_direct_and_multi_user() {
        let yaml = r#"
github.com:
    git_protocol: https
    user: alice
    users:
        bob:
            oauth_token: gho_bob_token
        alice:
            oauth_token: gho_alice_token
ghe.corp.internal:
    oauth_token: "ghp_corp_secret" # inline comment
    user: dev
empty.example.com:
    oauth_token: ""
    user: nobody
"#;
        assert_eq!(
            parse_cli_config(ForgeKind::GitHub, yaml, "github.com").as_deref(),
            Some("gho_alice_token")
        );
        assert_eq!(
            parse_cli_config(ForgeKind::GitHub, yaml, "WWW.GITHUB.COM").as_deref(),
            Some("gho_alice_token")
        );
        assert_eq!(
            parse_cli_config(ForgeKind::GitHub, yaml, "ghe.corp.internal").as_deref(),
            Some("ghp_corp_secret")
        );
        // Never leaks github.com credentials to another host
        assert!(parse_cli_config(ForgeKind::GitHub, yaml, "other.example.com").is_none());
        assert!(parse_cli_config(ForgeKind::GitHub, yaml, "empty.example.com").is_none());
    }

    #[test]
    fn parses_glab_config_strictly_by_host() {
        let yaml = r#"
git_protocol: ssh
hosts:
    gitlab.com:
        token: glpat-public-123
        api_host: gitlab.com
    git.corp.local:
        token: 'glpat-corp-456'
        api_host: api.git.corp.local
    invent.kde.org:
        token: ""
"#;
        assert_eq!(
            parse_cli_config(ForgeKind::GitLab, yaml, "gitlab.com").as_deref(),
            Some("glpat-public-123")
        );
        assert_eq!(
            parse_cli_config(ForgeKind::GitLab, yaml, "git.corp.local").as_deref(),
            Some("glpat-corp-456")
        );
        assert_eq!(
            parse_cli_config(ForgeKind::GitLab, yaml, "api.git.corp.local").as_deref(),
            Some("glpat-corp-456")
        );
        assert!(parse_cli_config(ForgeKind::GitLab, yaml, "invent.kde.org").is_none());
        assert!(parse_cli_config(ForgeKind::GitLab, yaml, "salsa.debian.org").is_none());
    }

    #[test]
    fn parses_tea_config_and_prefers_default_login() {
        let yaml = r#"
logins:
- name: codeberg-secondary
  url: https://codeberg.org/
  token: tea_secondary
  default: false
- name: codeberg-main
  url: https://codeberg.org
  token: tea_primary
  default: true
- name: corp-forgejo
  url: https://git.corp.internal:3000
  token: tea_corp
  default: false
preferences:
  editor: true
"#;
        assert_eq!(
            parse_cli_config(ForgeKind::Gitea, yaml, "codeberg.org").as_deref(),
            Some("tea_primary")
        );
        assert_eq!(
            parse_cli_config(ForgeKind::Gitea, yaml, "git.corp.internal").as_deref(),
            Some("tea_corp")
        );
        assert!(parse_cli_config(ForgeKind::Gitea, yaml, "projects.blender.org").is_none());
    }

    #[test]
    fn reads_config_from_disk_file() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("hosts.yml");
        std::fs::write(&file, "github.com:\n  oauth_token: gho_disk_token\n").unwrap();

        let tok = discover_cli_token_from_file(ForgeKind::GitHub, "github.com", &file).unwrap();
        assert_eq!(tok.expose_secret(), "gho_disk_token");
        assert!(discover_cli_token_from_file(ForgeKind::GitHub, "127.0.0.1", &file).is_none());
    }

    #[test]
    fn recognizes_gh_logins_without_a_token_in_the_file() {
        let yaml =
            "github.com:\n    git_protocol: https\n    users:\n        alice:\n    user: alice\n";
        assert!(parse_cli_config(ForgeKind::GitHub, yaml, "github.com").is_none());
        assert!(gh_knows_host(yaml, "github.com"));
        assert!(!gh_knows_host(yaml, "alice"));
        assert!(!gh_knows_host(yaml, "ghe.corp.internal"));

        // The active login is in the keyring: the other user's token is not a substitute.
        let yaml = "github.com:\n    users:\n        alice:\n            oauth_token: gho_alice\n        bob:\n    user: bob\n";
        assert!(parse_cli_config(ForgeKind::GitHub, yaml, "github.com").is_none());
        assert!(gh_knows_host(yaml, "github.com"));
    }

    #[cfg(unix)]
    #[test]
    fn asks_gh_for_a_keyring_token_without_environment_tokens() {
        // A stand-in for `gh` that answers like it: environment tokens first, then the login.
        let fake = |script: &str| {
            let mut sh = Command::new("sh");
            sh.args(["-c", script, "gh"]);
            sh.env("GH_TOKEN", "env_token");
            sh.env("GH_ENTERPRISE_TOKEN", "env_enterprise_token");
            sh
        };
        let timeout = Duration::from_secs(5);
        let answer = r#"echo "${GH_TOKEN:-${GH_ENTERPRISE_TOKEN:-keyring_for_$4}}""#;
        let token = gh_auth_token(fake(answer), "github.com", timeout).unwrap();
        assert_eq!(token.expose_secret(), "keyring_for_github.com");

        assert!(gh_auth_token(fake("echo partial; exit 1"), "github.com", timeout).is_none());
        assert!(gh_auth_token(fake("true"), "github.com", timeout).is_none());
        assert!(gh_auth_token(Command::new("/nonexistent/gh"), "github.com", timeout).is_none());

        let started = Instant::now();
        let hung = gh_auth_token(
            fake("exec sleep 30"),
            "github.com",
            Duration::from_millis(50),
        );
        assert!(hung.is_none());

        // A background process that keeps the pipe open does not hold the answer back.
        let token = gh_auth_token(fake("sleep 30 & echo tok"), "github.com", timeout).unwrap();
        assert_eq!(token.expose_secret(), "tok");
        assert!(started.elapsed() < Duration::from_secs(10));
    }
}
