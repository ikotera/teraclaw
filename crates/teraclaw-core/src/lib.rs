//! teraclaw のコア（GUI・OS 非依存）。S0 では版の定数だけを置く。
//! データモデル・バックエンドの窓口は S1 で設計する（PLAN.md §8.2）。

/// ワークスペースの版（Cargo.toml の `[workspace.package] version`）。
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

#[cfg(test)]
mod tests {
    use super::VERSION;

    #[test]
    fn version_is_semver() {
        let parts: Vec<&str> = VERSION.split('.').collect();
        assert_eq!(parts.len(), 3, "版は MAJOR.MINOR.PATCH の形: {VERSION}");
        assert!(
            parts.iter().all(|p| p.parse::<u64>().is_ok()),
            "数字でない部分がある: {VERSION}"
        );
    }
}
