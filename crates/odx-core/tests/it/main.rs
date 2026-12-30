//! The integration tests: one binary, one module per area (shared setup lives in `flow`, `four_envs` and `support`).
mod flow;
mod four_envs;
#[path = "../support/mod.rs"]
mod support;

mod activity;
mod approvals;
mod audit;
mod authorization;
mod compare;
mod composite;
mod context;
mod contracts;
mod credentials;
mod favicon;
mod files;
mod headers;
mod health;
mod limits;
mod parity;
mod perf;
mod protocols;
mod proxy;
mod queries;
mod read_parity;
mod rule_migration;
mod rules;
mod settings;
mod shell;
mod socket;
mod sources;
mod subscriptions;
mod terminal;
mod tools;
mod transports;
mod unlock;
mod vault_format;
