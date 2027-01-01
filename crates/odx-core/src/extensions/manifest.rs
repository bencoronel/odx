//! What a plugin draft and a saved plugin share, spelled out without `..` so a new field cannot be left out.
use super::*;

/// Whether a saved plugin reaches exactly what a new draft declares (permissions, models, placements,
/// table views, hosts, tools, environments and declarative contributions); only a change of reach turns it off.
/// No `..`: a new field does not compile until someone decides here whether it is reach.
pub(super) fn keeps_reach(plugin: &Plugin, draft: &PluginDraft, scope: &[String]) -> bool {
    let PluginDraft {
        id: _,
        name: _,
        description: _,
        icon: _,
        html: _,
        actions: _,
        // As ids or names; `scope` is what they resolved to.
        environments: _,
        permissions,
        models,
        placements,
        table_views,
        hosts,
        tools,
        credential_flows,
        rule_packs,
        health_checks,
        environment_sources,
        resources,
        prompts,
        environment_facts,
        context_rules,
        links,
        events,
    } = draft;
    plugin.permissions == *permissions
        && plugin.models == *models
        && plugin.placements == *placements
        && plugin.table_views == *table_views
        && plugin.hosts == *hosts
        && plugin.tools == *tools
        && plugin.environments == scope
        && plugin.credential_flows == *credential_flows
        && plugin.rule_packs == *rule_packs
        && plugin.health_checks == *health_checks
        && plugin.environment_sources == *environment_sources
        && plugin.resources == *resources
        && plugin.prompts == *prompts
        && plugin.environment_facts == *environment_facts
        && plugin.context_rules == *context_rules
        && plugin.links == *links
        && plugin.events == *events
}

/// A saved version as the draft that saves it again.
impl From<Plugin> for PluginDraft {
    fn from(plugin: Plugin) -> Self {
        let Plugin {
            id,
            name,
            description,
            icon,
            html,
            permissions,
            models,
            placements,
            table_views,
            actions,
            hosts,
            tools,
            environments,
            credential_flows,
            rule_packs,
            health_checks,
            environment_sources,
            resources,
            prompts,
            environment_facts,
            context_rules,
            links,
            events,
            enabled: _,
            code_updates: _,
            author: _,
            updated_at: _,
        } = plugin;
        Self {
            id: Some(id),
            name,
            description,
            icon,
            html,
            permissions,
            models,
            placements,
            table_views,
            actions,
            hosts,
            tools,
            environments,
            credential_flows,
            rule_packs,
            health_checks,
            environment_sources,
            resources,
            prompts,
            environment_facts,
            context_rules,
            links,
            events,
        }
    }
}
