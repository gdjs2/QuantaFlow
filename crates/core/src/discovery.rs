//! OpenSSH config and private-key discovery. Secret contents are never returned.
use std::{
    env, fs,
    path::{Path, PathBuf},
};

use async_trait::async_trait;
use thiserror::Error;

use crate::model::DiscoveredHost;

pub type DiscoveryResult<T> = Result<T, DiscoveryError>;

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum DiscoveryError {
    #[error("could not read discovery input {path}: {reason}")]
    ReadInput { path: PathBuf, reason: String },
    #[error("discovery provider failed: {0}")]
    Provider(String),
}

#[async_trait]
pub trait HostDiscovery: Send + Sync {
    async fn discover_hosts(
        &self,
        additional_config_files: &[PathBuf],
    ) -> DiscoveryResult<Vec<DiscoveredHost>>;
    async fn discover_private_keys(
        &self,
        additional_key_files: &[PathBuf],
    ) -> DiscoveryResult<Vec<PathBuf>>;
}

/// OpenSSH config discovery for common client directives. This is intentionally
/// a discovery parser, not a replacement for `ssh` config evaluation.
#[derive(Debug, Clone, Default)]
pub struct OpenSshDiscovery;

#[derive(Debug, Clone, Default)]
struct ConfigValues {
    hostname: Option<String>,
    user: Option<String>,
    port: Option<u16>,
    identities: Vec<PathBuf>,
}
#[derive(Debug, Clone, Default)]
struct ConfigSection {
    hosts: Vec<String>,
    values: ConfigValues,
    source_file: PathBuf,
}

impl OpenSshDiscovery {
    pub fn resolve_host(
        &self,
        alias: &str,
        additional_config_files: &[PathBuf],
    ) -> DiscoveryResult<DiscoveredHost> {
        let files = config_paths(additional_config_files);
        let mut sections = Vec::new();
        let mut visited = Vec::new();
        for path in &files {
            if path.exists() {
                parse_file(path, &mut sections, &mut visited)?;
            }
        }
        let mut values = ConfigValues::default();
        let mut source_file = PathBuf::new();
        for section in sections {
            if section.hosts.is_empty() || host_matches(alias, &section.hosts) {
                if source_file.as_os_str().is_empty() && !section.hosts.is_empty() {
                    source_file.clone_from(&section.source_file);
                }
                merge(&mut values, section.values);
            }
        }
        Ok(DiscoveredHost {
            alias: alias.to_owned(),
            hostname: values.hostname.unwrap_or_else(|| alias.to_owned()),
            port: values.port,
            username: values.user,
            identity_files: values.identities,
            source_file,
        })
    }
}

fn home_dir() -> Option<PathBuf> {
    env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(PathBuf::from)
}
fn config_paths(additional: &[PathBuf]) -> Vec<PathBuf> {
    let mut paths = Vec::new();
    if let Some(home) = home_dir() {
        paths.push(home.join(".ssh/config"));
    }
    paths.extend(additional.iter().map(|path| expand_path(path)));
    #[cfg(unix)]
    {
        paths.push(PathBuf::from("/etc/ssh/ssh_config"));
    }
    #[cfg(windows)]
    if let Some(program_data) = env::var_os("PROGRAMDATA") {
        paths.push(PathBuf::from(program_data).join("ssh/ssh_config"));
    }
    paths
}
fn expand_path(path: &Path) -> PathBuf {
    let raw = path.to_string_lossy();
    if let Some(rest) = raw.strip_prefix("~/") {
        if let Some(home) = home_dir() {
            return home.join(rest);
        }
    }
    PathBuf::from(raw.replace("%d", &home_dir().unwrap_or_default().to_string_lossy()))
}
fn parse_file(
    path: &Path,
    output: &mut Vec<ConfigSection>,
    visited: &mut Vec<PathBuf>,
) -> DiscoveryResult<()> {
    let path = expand_path(path);
    if visited.contains(&path) {
        return Ok(());
    }
    visited.push(path.clone());
    let input = fs::read_to_string(&path).map_err(|e| DiscoveryError::ReadInput {
        path: path.clone(),
        reason: e.to_string(),
    })?;
    let mut current = ConfigSection::default();
    let mut has_section = false;
    for raw in input.lines() {
        let line = raw.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        let mut parts = line.split_whitespace();
        let directive = parts.next().unwrap_or("").to_ascii_lowercase();
        let values: Vec<_> = parts
            .map(|part| part.trim_matches(['\"', '\'']).to_owned())
            .collect();
        if directive == "host" {
            if has_section {
                output.push(current);
            }
            current = ConfigSection {
                hosts: values,
                values: ConfigValues::default(),
                source_file: path.clone(),
            };
            has_section = true;
            continue;
        }
        if directive == "include" {
            if has_section {
                let hosts = current.hosts.clone();
                output.push(current);
                current = ConfigSection {
                    hosts,
                    values: ConfigValues::default(),
                    source_file: path.clone(),
                };
                has_section = false;
            }
            for include in values {
                let include = expand_path(Path::new(&include));
                let include = if include.is_absolute() {
                    include
                } else {
                    path.parent().unwrap_or(Path::new(".")).join(include)
                };
                for matched in glob_config(&include) {
                    parse_file(&matched, output, visited)?;
                }
            }
            continue;
        }
        let Some(value) = values.first() else {
            continue;
        };
        match directive.as_str() {
            "hostname" => {
                current.values.hostname.get_or_insert(value.clone());
                has_section = true;
            }
            "user" => {
                current.values.user.get_or_insert(value.clone());
                has_section = true;
            }
            "port" => {
                if current.values.port.is_none() {
                    current.values.port = value.parse::<u16>().ok().filter(|v| *v != 0);
                }
                has_section = true;
            }
            "identityfile" => {
                current
                    .values
                    .identities
                    .push(expand_path(Path::new(value)));
                has_section = true;
            }
            _ => {}
        }
    }
    if has_section {
        output.push(current);
    }
    Ok(())
}
fn glob_config(path: &Path) -> Vec<PathBuf> {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    if !name.contains('*') && !name.contains('?') {
        return path.exists().then(|| path.to_owned()).into_iter().collect();
    }
    fs::read_dir(path.parent().unwrap_or(Path::new(".")))
        .ok()
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .filter(|entry| wildcard(&name, &entry.file_name().to_string_lossy()))
        .map(|entry| entry.path())
        .collect()
}
fn merge(target: &mut ConfigValues, source: ConfigValues) {
    if target.hostname.is_none() {
        target.hostname = source.hostname;
    }
    if target.user.is_none() {
        target.user = source.user;
    }
    if target.port.is_none() {
        target.port = source.port;
    }
    for path in source.identities {
        if !target.identities.contains(&path) {
            target.identities.push(path);
        }
    }
}
fn host_matches(host: &str, patterns: &[String]) -> bool {
    let mut matched = false;
    for pattern in patterns {
        if let Some(negative) = pattern.strip_prefix('!') {
            if wildcard(negative, host) {
                return false;
            }
        } else if wildcard(pattern, host) {
            matched = true;
        }
    }
    matched
}
fn wildcard(pattern: &str, value: &str) -> bool {
    let (mut p, mut v, mut star, mut retry) = (0, 0, None, 0);
    let (pattern, value) = (pattern.as_bytes(), value.as_bytes());
    while v < value.len() {
        if p < pattern.len() && (pattern[p] == b'?' || pattern[p].eq_ignore_ascii_case(&value[v])) {
            p += 1;
            v += 1;
        } else if p < pattern.len() && pattern[p] == b'*' {
            star = Some(p);
            p += 1;
            retry = v;
        } else if let Some(at) = star {
            p = at + 1;
            retry += 1;
            v = retry;
        } else {
            return false;
        }
    }
    while p < pattern.len() && pattern[p] == b'*' {
        p += 1;
    }
    p == pattern.len()
}
fn default_key_paths() -> Vec<PathBuf> {
    let Some(home) = home_dir() else {
        return Vec::new();
    };
    ["id_ed25519", "id_ecdsa", "id_rsa", "id_dsa"]
        .into_iter()
        .map(|name| home.join(".ssh").join(name))
        .collect()
}

#[async_trait]
impl HostDiscovery for OpenSshDiscovery {
    async fn discover_hosts(
        &self,
        additional_config_files: &[PathBuf],
    ) -> DiscoveryResult<Vec<DiscoveredHost>> {
        let files = config_paths(additional_config_files);
        let mut sections = Vec::new();
        let mut visited = Vec::new();
        for path in &files {
            if path.exists() {
                parse_file(path, &mut sections, &mut visited)?;
            }
        }
        let mut hosts = Vec::new();
        for section in sections
            .into_iter()
            .filter(|section| !section.hosts.is_empty())
        {
            for alias in section
                .hosts
                .iter()
                .filter(|host| !host.starts_with('!') && !host.contains('*') && !host.contains('?'))
            {
                if hosts
                    .iter()
                    .any(|host: &DiscoveredHost| host.alias == *alias)
                {
                    continue;
                }
                hosts.push(self.resolve_host(alias, additional_config_files)?);
            }
        }
        Ok(hosts)
    }
    async fn discover_private_keys(
        &self,
        additional_key_files: &[PathBuf],
    ) -> DiscoveryResult<Vec<PathBuf>> {
        let mut candidates = default_key_paths();
        candidates.extend(additional_key_files.iter().map(|path| expand_path(path)));
        let mut keys = Vec::new();
        for path in candidates {
            match fs::read_to_string(&path) {
                Ok(contents)
                    if contents.contains("-----BEGIN OPENSSH PRIVATE KEY-----")
                        || contents.contains("-----BEGIN RSA PRIVATE KEY-----")
                        || contents.contains("-----BEGIN EC PRIVATE KEY-----")
                        || contents.contains("-----BEGIN PRIVATE KEY-----") =>
                {
                    if !keys.contains(&path) {
                        keys.push(path);
                    }
                }
                Ok(_) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => {
                    return Err(DiscoveryError::ReadInput {
                        path,
                        reason: error.to_string(),
                    });
                }
            }
        }
        Ok(keys)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn resolves_aliases_and_first_value_wins_without_reading_secrets() {
        let temp = tempfile::tempdir().unwrap();
        let config = temp.path().join("config");
        fs::write(&config, "Host build\n  HostName build.example.test\n  User deploy\n  Port 2202\n  IdentityFile ~/.ssh/deploy_key\nHost *.example.test\n  User wildcard\n").unwrap();
        let host = OpenSshDiscovery
            .resolve_host("build", std::slice::from_ref(&config))
            .unwrap();
        assert_eq!(host.hostname, "build.example.test");
        assert_eq!(host.username.as_deref(), Some("deploy"));
        assert_eq!(host.port, Some(2202));
        assert!(host.identity_files[0].ends_with(".ssh/deploy_key"));
        assert_eq!(host.source_file, config);
    }
    #[test]
    fn wildcard_matching_honors_negated_patterns() {
        assert!(host_matches("node-1", &["node-*".into()]));
        assert!(!host_matches(
            "node-1",
            &["node-*".into(), "!node-1".into()]
        ));
    }

    #[tokio::test]
    async fn discovers_manual_private_key_paths_without_returning_key_contents() {
        let temp = tempfile::tempdir().unwrap();
        let key = temp.path().join("custom_key");
        fs::write(
            &key,
            "-----BEGIN OPENSSH PRIVATE KEY-----\nfixture-secret\n",
        )
        .unwrap();
        let found = OpenSshDiscovery
            .discover_private_keys(std::slice::from_ref(&key))
            .await
            .unwrap();
        assert!(found.contains(&key));
        assert!(found.iter().all(|path| path.file_name().is_some()));
    }
}
