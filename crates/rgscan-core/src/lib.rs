// SPDX-License-Identifier: GPL-3.0-or-later
//! RGScan's rules. This crate decides *what* should happen. It has no GUI and does no file
//! I/O: callers pass in paths that are already resolved, and do the reading and writing
//! themselves (SPECIFICATION §14).

#![forbid(unsafe_code)]

pub mod launch;
pub mod paths;
pub mod settings;
