//! Kernel by Quarter: the computer and software app.
//!
//! First slice: the "Agent sessions" view. `undo` holds the types of
//! the `quarter undo --json` contract, `sessions` the view model, `source` the read-only CLI calls.

/// Where a file really is, and a path as a person reads it: the same for every command here.
pub use quarter_engine::place;
/// The help of one command, the same way in every app.
pub use quarter_report::usage;

pub mod agent_copy;
pub mod agents;
pub mod analyse;
pub mod api;
pub mod battery;
pub mod boards;
pub mod budget;
pub mod c_code;
pub mod can;
pub mod capfile;
pub mod claude;
pub mod cmake_build;
pub mod code_nav;
pub mod code_now;
pub mod crash_blobs;
pub mod crash_cli;
pub mod cubemx;
pub mod math_cost;
pub mod svd;
mod rsp;
pub mod reset_halt;
pub mod flash_image;
mod esp_image;
pub mod esp_panic;
pub mod init_code;
mod init_ioc;
pub mod pin_config;
pub mod toolbox;
pub mod container_build;
pub mod remote;
pub mod task_flow;
pub mod soak;
pub mod irq_latency;
pub mod firmware_build;
pub mod probes;
mod debug_info;
pub mod chip_debug;
pub mod semihost;
mod elf_names;
pub mod fault_handler;
pub mod heap;
pub mod memory_faults;
pub mod profile;
pub mod serial_cli;
pub mod clocks;
pub mod connect;
pub mod config_why;
pub mod config_diff;
pub mod connections;
pub mod containers;
pub mod complexity;
pub mod conflicts;
pub mod coverage;
pub mod crash;
pub mod data;
pub mod decode;
pub mod deps;
pub mod sbom;
pub mod review_diff;
pub mod pins;
pub mod host_tests;
pub mod emulate;
pub mod more_b;
pub mod unit_tests;
pub mod agent_log;
mod agent_tests;
mod agent_weaker;
pub mod status;
pub mod soup;
pub mod sheet;
pub mod sdk_diff;
pub mod releases;
pub mod parts;
pub mod microros;
pub mod hsi;
pub mod errata;
pub mod driver;
pub mod design_doc;
pub mod fileops;
pub mod files;
pub mod findings;
pub mod field;
pub mod fixed_point;
pub mod field_triage;
pub mod fleet;
pub mod flash_wear;
pub mod format;
pub mod gaps;
pub mod gate;
pub mod get;
pub mod git;
pub mod hexview;
pub mod hosting;
pub mod impact;
pub mod tour;
pub mod irq_review;
pub mod sleep_check;
pub mod board_pick;
pub mod jira;
pub mod in_service;
pub mod in_service_watch;
pub mod known;
pub mod limits;
pub mod link_check;
pub mod lib_versions;
pub mod loop_timing;
pub mod machine;
pub mod markdown;
pub mod migrate;
pub mod mocks;
pub mod monitor;
mod nvd;
mod ocd_memory;
pub mod overview;
pub mod packets;
pub mod power_states;
pub mod prefs;
pub mod problems;
pub mod project;
pub mod pwm;
pub mod record;
pub mod reset_cause;
pub mod release;
pub mod risks;
pub mod rollback;
pub mod rules;
pub mod rtos_config;
pub mod rtos_threads;
pub mod rtt;
pub mod run_task;
pub mod safe_state;
pub mod safe_trace;
pub mod secrets;
pub mod secure_image;
pub mod sample;
pub mod same_build;
pub mod sessions;
pub mod shared_data;
pub mod size;
pub mod state_machine;
pub mod sign_image;
pub mod sniff;
pub mod spec_test;
pub mod stack_budget;
pub mod support;
pub mod source;
pub mod swo;
pub mod target_state;
pub mod take_back;
pub mod tasks;
pub mod threads;
pub mod told;
pub mod tools;
pub mod trace;
pub mod trust;
pub mod undo;
pub mod upload;
mod values;
pub mod variants;
pub mod vault;
pub mod walk;
pub mod why;

use quarter_shell::{accent, base_palette, AppInfo, Capability, Palette};

pub fn app() -> AppInfo {
    AppInfo { name: "Kernel", discipline: "computer and software", accent: accent::KERNEL }
}

/// The base commands plus this discipline's first ones.
pub fn palette() -> Palette {
    let mut p = base_palette();
    p.register("kernel.sessions", "Show agent sessions", Capability::Checkpoints).expect("unique");
    p.register("kernel.undo", "Undo the last agent change", Capability::Checkpoints).expect("unique");
    p.register("kernel.db-checkpoint", "Checkpoint a database", Capability::Checkpoints).expect("unique");
    p.register("kernel.compare-configs", "Compare two config files", Capability::Compare).expect("unique");
    p.register("kernel.compare-lockfiles", "Compare two lockfiles", Capability::Compare).expect("unique");
    p.register("kernel.compare-test-runs", "Compare two JUnit test runs", Capability::Compare).expect("unique");
    p
}

#[cfg(test)]
mod tests {
    #[test]
    fn registers_its_commands() {
        assert!(super::palette().len() > 4);
    }

}

/// Milliseconds since 1970 of a time as programs write it, such as 2026-12-13T10:00:00Z.
pub fn when_ms(rfc3339: &str) -> Option<u64> {
    chrono::DateTime::parse_from_rfc3339(rfc3339).ok()?.timestamp_millis().try_into().ok()
}

/// Readers that no real file has proven, with what is not known: it stands at the top of every page (quarter_report).
pub fn unproven() -> Vec<(String, String)> {
    vec![
        ("Chips other than Cortex-M".into(), "only Cortex-M crashes were tried: 6 real crashes on three chips".into()),
        ("Zephyr core dumps".into(), "read by Zephyr's published layout; no dump from a real board has been tried".into()),
        ("ESP-IDF crashes".into(), "read as ESP-IDF's documentation prints them, for Xtensa (ESP32, S2, S3) and RISC-V (ESP32-C3, C6, H2); no crash of a real ESP32 and no ELF built for Xtensa or RISC-V have been tried, only ELF files made in the tests".into()),
    ]
}

