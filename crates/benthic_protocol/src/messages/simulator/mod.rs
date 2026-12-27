/// UI Message for disabling the simulator.
/// Received when the user is disconnected on the server's side
pub mod disable_simulator;
/// Error messages sent to the UI
pub mod error_message;
/// Message sent from the UI to the core to reprocess an orphaned object, and check if its parent
/// has arrived.
pub mod orphan_objects;
