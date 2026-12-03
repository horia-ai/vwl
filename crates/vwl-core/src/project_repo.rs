use crate::error::{Result, VwlError};
use serde_yaml::{Mapping, Value};
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProjectRepoSource {
    Flag,
    ProjectYaml,
    Origin,
}

impl ProjectRepoSource {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Flag => "flag",
            Self::ProjectYaml => "project.yaml",
            Self::Origin => "origin",
        }
    }
}

impl fmt::Display for ProjectRepoSource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectRepoResolution {
    pub repo: String,
    pub source: ProjectRepoSource,
}

pub struct ProjectRepo;

impl ProjectRepo {
    pub fn resolve(repo_root: &Path, flag: Option<&str>) -> Result<String> {
        Ok(Self::resolve_with_source(repo_root, flag)?.repo)
    }

    pub fn resolve_with_source(
        repo_root: &Path,
        flag: Option<&str>,
    ) -> Result<ProjectRepoResolution> {
        if let Some(flag_value) = flag {
            return Ok(ProjectRepoResolution {
                repo: Self::validate_owner_repo(flag_value)?,
                source: ProjectRepoSource::Flag,
            });
        }

        if let Some(repo) = Self::from_project_yaml(repo_root)? {
            return Ok(ProjectRepoResolution {
                repo,
                source: ProjectRepoSource::ProjectYaml,
            });
        }

        if let Some(repo) = Self::from_origin(repo_root)? {
            return Ok(ProjectRepoResolution {
                repo,
                source: ProjectRepoSource::Origin,
            });
        }

        Err(VwlError::InvalidTask(
            "Could not determine this project's GitHub repository. Pass --repo <owner/repo> or run `vwl project repo set <owner/repo>`."
                .to_string(),
        ))
    }

    pub fn ensure_project_yaml_repository(
        repo_root: &Path,
        default_name: Option<&str>,
    ) -> Result<Option<String>> {
        let project_yaml = Self::project_yaml_path(repo_root);
        if !project_yaml.exists() {
            if let Some(parent) = project_yaml.parent() {
                fs::create_dir_all(parent)?;
            }

            let repo_from_origin = Self::from_origin(repo_root)?;
            let repo_name = repo_from_origin
                .as_deref()
                .and_then(|repo| repo.split_once('/').map(|(_, repo_name)| repo_name))
                .unwrap_or("project");
            let default_name = default_name.unwrap_or(repo_name);
            let repository = repo_from_origin
                .as_ref()
                .map(|repo| format!("https://github.com/{repo}"))
                .unwrap_or_default();
            let content = format!(
                "name: \"{}\"\nrepository: \"{}\"\ndescription: \"VWL Decentralized Project\"\ntopics: [\"vwl-project\"]\nroles: []\n",
                default_name, repository
            );
            fs::write(&project_yaml, content)?;
            return Ok(repo_from_origin);
        }

        if let Some(repo) = Self::from_project_yaml(repo_root)? {
            return Ok(Some(repo));
        }

        let repo_from_origin = Self::from_origin(repo_root)?;
        if let Some(repo) = repo_from_origin.as_deref() {
            Self::write_project_yaml_repository(repo_root, repo, default_name)?;
        }

        Ok(repo_from_origin)
    }

    pub fn write_project_yaml_repository(
        repo_root: &Path,
        repo: &str,
        default_name: Option<&str>,
    ) -> Result<()> {
        let repo = Self::validate_owner_repo(repo)?;
        let project_yaml = Self::project_yaml_path(repo_root);
        if let Some(parent) = project_yaml.parent() {
            fs::create_dir_all(parent)?;
        }

        let mut value = match Self::read_project_yaml_value(repo_root)? {
            Some(existing) => existing,
            None => Value::Mapping(Mapping::new()),
        };
        let map = value.as_mapping_mut().ok_or_else(|| {
            VwlError::InvalidTask(
                ".vwl/project.yaml must contain a top-level YAML mapping".to_string(),
            )
        })?;

        let repo_name = repo
            .split_once('/')
            .map(|(_, repo_name)| repo_name)
            .unwrap_or("project");
        let default_name = default_name.unwrap_or(repo_name);

        Self::insert_if_missing(map, "name", Value::String(default_name.to_string()));
        Self::insert_if_missing(
            map,
            "description",
            Value::String("VWL Decentralized Project".to_string()),
        );
        Self::insert_if_missing(
            map,
            "topics",
            Value::Sequence(vec![Value::String("vwl-project".to_string())]),
        );
        Self::insert_if_missing(map, "roles", Value::Sequence(Vec::new()));
        map.insert(
            Value::String("repository".to_string()),
            Value::String(format!("https://github.com/{repo}")),
        );

        let yaml = serde_yaml::to_string(&value)
            .map_err(|e| VwlError::SerializationError(e.to_string()))?;
        fs::write(project_yaml, yaml)?;
        Ok(())
    }

    pub fn validate_owner_repo(input: &str) -> Result<String> {
        let trimmed = input.trim().trim_matches('/');
        let mut parts = trimmed.split('/');
        let owner = parts.next().unwrap_or_default();
        let repo = parts.next().unwrap_or_default();

        if owner.is_empty() || repo.is_empty() || parts.next().is_some() {
            return Err(VwlError::InvalidTask(format!(
                "Invalid repository '{input}'. Expected owner/repo."
            )));
        }

        if !Self::valid_component(owner) || !Self::valid_component(repo) {
            return Err(VwlError::InvalidTask(format!(
                "Invalid repository '{input}'. Expected owner/repo."
            )));
        }

        Ok(format!("{owner}/{repo}"))
    }

    fn from_project_yaml(repo_root: &Path) -> Result<Option<String>> {
        let Some(value) = Self::read_project_yaml_value(repo_root)? else {
            return Ok(None);
        };

        let Some(raw_repo) = Self::mapping_value(&value, "repository").and_then(Value::as_str)
        else {
            return Ok(None);
        };
        let raw_repo = raw_repo.trim();
        if raw_repo.is_empty() {
            return Ok(None);
        }

        Self::parse_project_yaml_repository(raw_repo).map(Some)
    }

    fn from_origin(repo_root: &Path) -> Result<Option<String>> {
        let output = match Command::new("git")
            .args(["remote", "get-url", "origin"])
            .current_dir(repo_root)
            .output()
        {
            Ok(output) => output,
            Err(_) => return Ok(None),
        };

        if !output.status.success() {
            return Ok(None);
        }

        let url = String::from_utf8_lossy(&output.stdout).trim().to_string();
        Ok(parse_remote_url(&url).map(|(owner, repo)| format!("{owner}/{repo}")))
    }

    fn parse_project_yaml_repository(input: &str) -> Result<String> {
        if input.contains("://") || input.starts_with("git@") {
            return parse_remote_url(input)
                .map(|(owner, repo)| format!("{owner}/{repo}"))
                .ok_or_else(|| {
                    VwlError::InvalidTask(
                        "Invalid `repository` in .vwl/project.yaml. Expected owner/repo or a GitHub remote URL."
                            .to_string(),
                    )
                });
        }

        Self::validate_owner_repo(input).map_err(|_| {
            VwlError::InvalidTask(
                "Invalid `repository` in .vwl/project.yaml. Expected owner/repo or a GitHub remote URL."
                    .to_string(),
            )
        })
    }

    fn read_project_yaml_value(repo_root: &Path) -> Result<Option<Value>> {
        let project_yaml = Self::project_yaml_path(repo_root);
        if !project_yaml.exists() {
            return Ok(None);
        }

        let raw = fs::read_to_string(project_yaml)?;
        if raw.trim().is_empty() {
            return Ok(Some(Value::Mapping(Mapping::new())));
        }

        let value =
            serde_yaml::from_str(&raw).map_err(|e| VwlError::SerializationError(e.to_string()))?;
        Ok(Some(value))
    }

    fn insert_if_missing(map: &mut Mapping, key: &str, value: Value) {
        let key_value = Value::String(key.to_string());
        if !map.contains_key(&key_value) {
            map.insert(key_value, value);
        }
    }

    fn mapping_value<'a>(value: &'a Value, key: &str) -> Option<&'a Value> {
        value
            .as_mapping()
            .and_then(|map| map.get(Value::String(key.to_string())))
    }

    fn project_yaml_path(repo_root: &Path) -> PathBuf {
        repo_root.join(".vwl").join("project.yaml")
    }

    fn valid_component(component: &str) -> bool {
        component
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
    }
}

pub fn parse_remote_url(url: &str) -> Option<(String, String)> {
    let trimmed = url.trim();
    if trimmed.is_empty() {
        return None;
    }

    if let Some(rest) = trimmed.strip_prefix("https://") {
        let host_and_path = rest.rsplit_once('@').map_or(rest, |(_, tail)| tail);
        let path = host_and_path.strip_prefix("github.com/")?;
        return parse_remote_path(path);
    }

    if let Some(rest) = trimmed.strip_prefix("ssh://") {
        let host_and_path = rest.rsplit_once('@').map_or(rest, |(_, tail)| tail);
        let path = host_and_path.strip_prefix("github.com/")?;
        return parse_remote_path(path);
    }

    if let Some(path) = trimmed.strip_prefix("git@github.com:") {
        return parse_remote_path(path);
    }

    None
}

fn parse_remote_path(path: &str) -> Option<(String, String)> {
    let mut normalized = path.trim().trim_start_matches('/').trim_end_matches('/');
    if let Some(stripped) = normalized.strip_suffix(".git") {
        normalized = stripped;
    }
    normalized = normalized.trim_end_matches('/');

    let mut parts = normalized.split('/');
    let owner = parts.next()?;
    let repo = parts.next()?;
    if owner.is_empty() || repo.is_empty() || parts.next().is_some() {
        return None;
    }

    Some((owner.to_string(), repo.to_string()))
}
