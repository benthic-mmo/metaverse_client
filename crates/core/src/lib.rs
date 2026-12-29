//! # Metaverse Core
//!
//! This crate contains a modular, asyncronous backend for open metaverse viewers. The core's scope
//! is to handle all packet IO between the core and the server, and between the core and the UI,
//! allowing UI projects to only have to worry about display and managing player input.
//!
//! ## Goals
//! - Enable completely async client-server processing using the actix actor system
//! - Fully seperate UI and core concerns, using inter-process UDP packets to allow communication between the server and the player
//! - Fully seperate core and packet parsing conerns, using only well-defined structs throughout the project
//! - Handle as much mesh and vertex math as possible in the core, allowing UI and mesh generation to be handled with as few gotchas as possible
//! - Complete and understandable documentation
//! - Create developer-friendly APIs that can be used in lieu of the more confusing opensimulator/secondlife APIs.
//!
//!## Current Status
//! <div class="warning">Work In Progress</div>
//! This crate is under active development, and is not suitable for production use. APIs may change
//! frequently, and many protocol features are currently unimplemented.
#![warn(missing_docs)]
/// Handles creating internal actors for handling threads
pub mod actors;
/// Handles mailbox events to do with handling avatars
pub mod avatar;
/// Handles mailbox events required for establishing viewer capabilities
pub mod capabilities;
/// Handles mailbox events for generating land and environment
pub mod environment;
/// This module stores custom error definitions
pub mod errors;
/// Handles mailbox events for handling and updating inventory
pub mod inventory;
/// Handles logging in
pub mod login;
/// Handles mailbox events for retrieving and rendering objects
pub mod objects;
/// Handles mailbox events required for opening and maintaining the session
pub mod session;
/// handles packet sending between UI and core, and core and server
pub mod transport;
/// Handles messages for interactions with the UI
pub mod ui_interactions;

pub mod download_queue;

use glam::Quat;
/// Global constant coordinate conversion.
/// this converts the y-up opensim space into z-up benthic space.
/// this allows for easy use in things like Bevy and Godot.
/// the z-up feature is on by default.
/// if it is turned off, benthic uses the standard opensim y-up space.
#[cfg(feature = "z-up")]
const COORDINATE_CONVERSION: Quat = Quat::from_xyzw(
    0.0,
    std::f32::consts::FRAC_1_SQRT_2,
    std::f32::consts::FRAC_1_SQRT_2,
    0.0,
);

#[cfg(not(feature = "z-up"))]
const COORDINATE_CONVERSION: Quat = Quat::IDENTITY;
