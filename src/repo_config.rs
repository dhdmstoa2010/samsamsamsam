use anyhow::{Context, Result, ensure};
use serde::Deserialize;

pub const CONFIG_PATH: &str = ".pr-reviewer.json";

const MAX_CONFIG_BYTES: usize = 16 * 1024;
const MAX_PATTERNS: usize = 50;
const MAX_PATH_INSTRUCTIONS: usize = 10;
const MAX_PATTERN_CHARS: usize = 200;
const MAX_PATTERN_STARS: usize = 4;
const MAX_STYLE_CHARS: usize = 500;
const MAX_INSTRUCTION_CHARS: usize = 2_000;
const MAX_PATH_INSTRUCTION_CHARS: usize = 500;
const MAX_FINDINGS_LIMIT: usize = 20;
const MAX_WAIT_SECS: u64 = 300;

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Strictness {
    #[default]
    Chill,
    Assertive,
}

#[derive(Clone, Debug, Deserialize)]
pub struct PathInstruction {
    pub path: String,
    pub instructions: String,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(default)]
pub struct RepoConfig {
    pub enabled: bool,
    pub style: Option<String>,
    pub instructions: Option<String>,
    pub strictness: Strictness,
    pub ignore_paths: Vec<String>,
    pub path_instructions: Vec<PathInstruction>,
    pub inline_comments: bool,
    pub suggestions: bool,
    pub diagram: bool,
    pub max_findings: usize,
    pub wait_for_checks_secs: u64,
}

impl Default for RepoConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            style: None,
            instructions: None,
            strictness: Strictness::default(),
            ignore_paths: Vec::new(),
            path_instructions: Vec::new(),
            inline_comments: true,
            suggestions: true,
            diagram: true,
            max_findings: 8,
            wait_for_checks_secs: 0,
        }
    }
}

impl RepoConfig {
    pub fn parse(text: &str) -> Result<Self> {
        ensure!(text.len() <= MAX_CONFIG_BYTES, "설정 파일이 너무 큽니다");
        let mut config: Self =
            serde_json::from_str(text).context("설정 파일의 JSON 형식을 확인하세요")?;
        config.normalize();
        Ok(config)
    }

    pub fn is_ignored(&self, path: &str) -> bool {
        self.ignore_paths
            .iter()
            .any(|pattern| glob_match(pattern, path))
    }

    pub fn instructions_for(&self, paths: &[&str]) -> Vec<&PathInstruction> {
        self.path_instructions
            .iter()
            .filter(|entry| paths.iter().any(|path| glob_match(&entry.path, path)))
            .collect()
    }

    pub fn without_inline(&self) -> Self {
        let mut config = self.clone();
        config.inline_comments = false;
        config
    }

    fn normalize(&mut self) {
        self.style = self
            .style
            .take()
            .map(|style| clip_chars(&style, MAX_STYLE_CHARS))
            .filter(|style| !style.trim().is_empty());
        self.instructions = self
            .instructions
            .take()
            .map(|text| clip_chars(&text, MAX_INSTRUCTION_CHARS))
            .filter(|text| !text.trim().is_empty());

        self.ignore_paths.retain(|pattern| valid_pattern(pattern));
        self.ignore_paths.truncate(MAX_PATTERNS);

        self.path_instructions
            .retain(|entry| valid_pattern(&entry.path) && !entry.instructions.trim().is_empty());
        self.path_instructions.truncate(MAX_PATH_INSTRUCTIONS);
        for entry in &mut self.path_instructions {
            entry.instructions = clip_chars(&entry.instructions, MAX_PATH_INSTRUCTION_CHARS);
        }

        self.max_findings = self.max_findings.clamp(1, MAX_FINDINGS_LIMIT);
        self.wait_for_checks_secs = self.wait_for_checks_secs.min(MAX_WAIT_SECS);
    }
}

fn valid_pattern(pattern: &str) -> bool {
    !pattern.is_empty()
        && pattern.chars().count() <= MAX_PATTERN_CHARS
        && pattern.matches('*').count() <= MAX_PATTERN_STARS
}

fn clip_chars(value: &str, max_chars: usize) -> String {
    value.chars().take(max_chars).collect()
}

pub fn glob_match(pattern: &str, text: &str) -> bool {
    fn matches(pattern: &[u8], text: &[u8]) -> bool {
        match pattern.first() {
            None => text.is_empty(),
            Some(b'*') if pattern.get(1) == Some(&b'*') => {
                let slash = pattern.get(2) == Some(&b'/');
                let rest = &pattern[if slash { 3 } else { 2 }..];
                (0..=text.len())
                    .filter(|&index| !slash || index == 0 || text[index - 1] == b'/')
                    .any(|index| matches(rest, &text[index..]))
            }
            Some(b'*') => {
                let rest = &pattern[1..];
                let limit = text
                    .iter()
                    .position(|&byte| byte == b'/')
                    .unwrap_or(text.len());
                (0..=limit).any(|index| matches(rest, &text[index..]))
            }
            Some(b'?') => {
                matches!(text.first(), Some(&byte) if byte != b'/')
                    && matches(&pattern[1..], &text[1..])
            }
            Some(&byte) => text.first() == Some(&byte) && matches(&pattern[1..], &text[1..]),
        }
    }

    matches(pattern.as_bytes(), text.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn glob_handles_single_and_double_stars() {
        assert!(glob_match("*.png", "logo.png"));
        assert!(!glob_match("*.png", "assets/logo.png"));
        assert!(glob_match("**/*.png", "assets/img/logo.png"));
        assert!(glob_match("**/*.png", "logo.png"));
        assert!(glob_match("target/**", "target/debug/app"));
        assert!(glob_match("src/?ain.rs", "src/main.rs"));
        assert!(!glob_match("**/lock.json", "x/unlock.json"));
        assert!(glob_match("Cargo.lock", "Cargo.lock"));
        assert!(!glob_match("Cargo.lock", "Cargo.toml"));
    }

    #[test]
    fn parses_partial_config_with_defaults_and_clamps_values() {
        let config = RepoConfig::parse(
            r#"{
                "strictness": "assertive",
                "ignore_paths": ["**/*.lock", "", "a/**/**/**/**/**/b"],
                "path_instructions": [
                    { "path": "src/**", "instructions": "에러 처리를 꼼꼼히 봐줘" },
                    { "path": "docs/**", "instructions": "   " }
                ],
                "max_findings": 500,
                "wait_for_checks_secs": 9999
            }"#,
        )
        .unwrap();

        assert_eq!(config.strictness, Strictness::Assertive);
        assert_eq!(config.ignore_paths, ["**/*.lock"]);
        assert_eq!(config.path_instructions.len(), 1);
        assert_eq!(config.max_findings, MAX_FINDINGS_LIMIT);
        assert_eq!(config.wait_for_checks_secs, MAX_WAIT_SECS);
        assert!(config.enabled && config.inline_comments && config.suggestions && config.diagram);
        assert!(config.is_ignored("Cargo.lock"));
        assert!(config.is_ignored("pkg/yarn.lock"));
        assert!(!config.is_ignored("src/main.rs"));
        assert_eq!(config.instructions_for(&["src/main.rs"]).len(), 1);
        assert!(config.instructions_for(&["README.md"]).is_empty());
    }

    #[test]
    fn rejects_invalid_or_oversized_config() {
        assert!(RepoConfig::parse("not json").is_err());
        assert!(RepoConfig::parse(&" ".repeat(MAX_CONFIG_BYTES + 1)).is_err());
    }
}
