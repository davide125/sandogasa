// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Registry of available health checks.

use crate::check::{CostTier, HealthCheck};

/// A registry of checks available to the tool. Built once at startup.
pub struct Registry {
    checks: Vec<Box<dyn HealthCheck>>,
}

impl Registry {
    /// Create an empty registry.
    pub fn new() -> Self {
        Self { checks: Vec::new() }
    }

    /// Register a check.
    pub fn register(&mut self, check: Box<dyn HealthCheck>) {
        self.checks.push(check);
    }

    /// Iterate over all registered checks.
    pub fn all(&self) -> impl Iterator<Item = &dyn HealthCheck> {
        self.checks.iter().map(|c| c.as_ref())
    }

    /// Find a check by id.
    pub fn get(&self, id: &str) -> Option<&dyn HealthCheck> {
        self.checks
            .iter()
            .map(|c| c.as_ref())
            .find(|c| c.id() == id)
    }

    /// Iterate over checks matching the given cost tier.
    pub fn by_tier(&self, tier: CostTier) -> impl Iterator<Item = &dyn HealthCheck> {
        self.checks
            .iter()
            .map(|c| c.as_ref())
            .filter(move |c| c.cost_tier() == tier)
    }
}

impl Default for Registry {
    fn default() -> Self {
        Self::new()
    }
}

/// Build the default registry with all MVP checks wired in.
pub fn default_registry() -> Registry {
    let mut reg = Registry::new();
    reg.register(Box::new(crate::checks::maintainer_count::MaintainerCount));
    reg.register(Box::new(crate::checks::bug_count::BugCount));
    reg.register(Box::new(crate::checks::pending_update::PendingUpdate));
    reg.register(Box::new(crate::checks::dependency_health::DependencyHealth));
    reg.register(Box::new(crate::checks::justified::Justified));
    reg.register(Box::new(crate::checks::dependents::Dependents));
    reg.register(Box::new(crate::checks::retired_kept::RetiredKept));
    reg.register(Box::new(crate::checks::orphan_acl::OrphanAcl));
    reg
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::sync::Arc;

    use super::*;
    use crate::check::{CheckResult, entry_key};
    use crate::context::Context;

    /// A check with only what every check must say.
    struct Bare;

    impl HealthCheck for Bare {
        fn id(&self) -> &'static str {
            "bare"
        }

        fn description(&self) -> &'static str {
            "a check with the defaults"
        }

        fn cost_tier(&self) -> CostTier {
            CostTier::Cheap
        }

        fn run(&self, _: &str, _: Option<&str>, _: &Context) -> Result<CheckResult, String> {
            Ok(CheckResult {
                data: serde_json::json!({"ok": true}),
            })
        }
    }

    #[test]
    fn the_default_registry_has_every_check_once_by_id_and_tier() {
        let reg = default_registry();
        let ids: Vec<&str> = reg.all().map(|c| c.id()).collect();
        assert_eq!(
            ids,
            [
                "maintainer_count",
                "bug_count",
                "pending_update",
                "dependency_health",
                "justified",
                "dependents",
                "retired_kept",
                "orphan_acl",
            ]
        );
        assert!(reg.all().all(|c| !c.description().is_empty()));
        assert_eq!(reg.get("justified").map(|c| c.id()), Some("justified"));
        assert!(reg.get("nothing").is_none());
        let tiers = [CostTier::Cheap, CostTier::Medium, CostTier::Expensive];
        let counted: usize = tiers.iter().map(|t| reg.by_tier(*t).count()).sum();
        assert_eq!(counted, ids.len());
        assert_eq!(Registry::default().all().count(), 0);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_check_s_defaults_need_nothing_and_print_its_data() {
        let ctx = Context::for_test(
            Arc::new(sandogasa_bugzilla::BzClient::new("http://127.0.0.1:9")),
            Arc::new(sandogasa_distgit::DistGitClient::with_base_url(
                "http://127.0.0.1:9",
            )),
            BTreeMap::new(),
            None,
        );
        assert!(!Bare.needs_workspace());
        assert_eq!(Bare.variants(&ctx), [None]);
        let data = Bare.run("x", None, &ctx).unwrap().data;
        assert_eq!(Bare.format_result(&data), r#"{"ok":true}"#);
        assert_eq!(entry_key("bug_count", None), "bug_count");
        assert_eq!(entry_key("bug_count", Some("f44")), "bug_count:f44");
    }
}
