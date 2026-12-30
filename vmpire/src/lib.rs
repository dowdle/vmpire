//! VMpire: web-based management of KVM virtual machines through libvirt.

pub mod access;
pub mod accounts;
pub mod config;
pub mod cpu;
pub mod db;
pub mod desktop;
pub mod distro;
pub mod addresses;
pub mod diskops;
pub mod edit;
pub mod groups;
pub mod guard;
pub mod export;
pub mod grow;
pub mod helper;
pub mod host;
pub mod hv;
pub mod images;
pub mod isocatalog;
pub mod profiles;
pub mod roster;
pub mod service_user;
pub mod spec;
pub mod guest;
pub mod log;
pub mod catalog;
pub mod cloudinit;
pub mod customize;
pub mod dash;
pub mod mail;
pub mod memory;
pub mod metrics;
pub mod moves;
pub mod people;
pub mod relink;
pub mod report;
pub mod pools;
pub mod reach;
pub mod storage;
pub mod storage_setup;
pub mod templates;
pub mod update;
pub mod web;

/// Default location of the configuration file.
pub const DEFAULT_CONFIG: &str = "/etc/vmpire/vmpire.conf";
