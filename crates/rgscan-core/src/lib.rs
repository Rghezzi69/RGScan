// SPDX-License-Identifier: GPL-3.0-or-later
//! RGScan's rules. This crate decides *what* should happen. It has no GUI and does no file
//! I/O: callers pass in paths that are already resolved, and do the reading and writing
//! themselves (SPECIFICATION §14).

#![forbid(unsafe_code)]

pub mod arrangement;
pub mod dates;
pub mod dating;
pub mod event_info;
pub mod folder_name;
pub mod grouping;
pub mod launch;
pub mod membership;
pub mod model;
pub mod naming;
pub mod paths;
pub mod plan;
pub mod preview;
pub mod project;
pub mod scan_metadata;
pub mod selection;
pub mod settings;
pub mod text;
pub mod validate;
