//! Router CAM: SolidCraft sketches to G-code for the Onefinity Redline controller.
//! Plain Rust with native tests; the CAM panel plugin (`../router-cam-src`) is the
//! WebAssembly glue SolidCraft calls.
pub mod camjob;
pub mod carveco;
pub mod gcode;
pub mod panel;
pub mod path;
pub mod relief;
pub mod sim;
pub mod preview;
pub mod sketch;
pub mod tdb;
pub mod vcarve;
pub mod verify;
