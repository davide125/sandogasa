// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Whether a package is kept on purpose.
//!
//! The kondo workflow's central question, asked here as a standing
//! fact rather than at cull time: is the package named by any of the
//! workspace's essential inventories — a keep, a walked closure, a
//! derived dependency inventory, a retired-but-kept list? One that is
//! not is one `poi-tracker kondo` would offer to cull, and a report
//! that says so over time shows the drift as it happens.

use crate::check::{CheckResult, CostTier, HealthCheck};
use crate::context::Context;

pub struct Justified;

impl HealthCheck for Justified {
    fn id(&self) -> &'static str {
        "justified"
    }

    fn description(&self) -> &'static str {
        "Whether an essential inventory of the workspace names the package (needs -w)"
    }

    fn cost_tier(&self) -> CostTier {
        CostTier::Cheap
    }

    fn needs_workspace(&self) -> bool {
        true
    }

    fn run(
        &self,
        package: &str,
        _variant: Option<&str>,
        ctx: &Context,
    ) -> Result<CheckResult, String> {
        let ws = ctx.workspace.as_ref().ok_or("needs a workspace (-w)")?;
        Ok(CheckResult {
            data: serde_json::json!({ "justified": ws.essential.contains(package) }),
        })
    }

    fn format_result(&self, data: &serde_json::Value) -> String {
        if data["justified"].as_bool().unwrap_or(false) {
            "in an essential inventory".to_string()
        } else {
            "in no essential inventory — kondo would offer to cull it".to_string()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A context whose services are at `uri`, with the workspace
    /// `ws` if any.
    fn ctx(uri: &str, ws: Option<crate::context::WorkspaceFacts>) -> Context {
        let mut ctx = Context::for_test(
            std::sync::Arc::new(sandogasa_bugzilla::BzClient::new(uri)),
            std::sync::Arc::new(sandogasa_distgit::DistGitClient::with_base_url(uri)),
            std::collections::BTreeMap::new(),
            None,
        );
        ctx.workspace = ws.map(std::sync::Arc::new);
        ctx
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_package_is_justified_when_an_essential_inventory_names_it() {
        let mut ws = crate::context::WorkspaceFacts::default();
        ws.essential.insert("kept".into());
        let ctx = ctx("http://127.0.0.1:9", Some(ws));
        assert!(Justified.needs_workspace());
        assert_eq!(Justified.cost_tier(), CostTier::Cheap);
        let kept = Justified.run("kept", None, &ctx).unwrap().data;
        assert_eq!(Justified.format_result(&kept), "in an essential inventory");
        let other = Justified.run("other", None, &ctx).unwrap().data;
        assert!(
            Justified
                .format_result(&other)
                .contains("kondo would offer to cull it")
        );
        let without = super::tests::ctx("http://127.0.0.1:9", None);
        assert!(Justified.run("kept", None, &without).is_err());
    }
}
