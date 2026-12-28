//! macOS has no SSTP client, so there is no whole-device tunnel here. The
//! engine never offers those locations; these stand in for `ras.rs`.
pub async fn connect(_host: &str, _split: bool) -> Result<(), String> { Err("Whole device locations are not available on a Mac.".into()) }
pub async fn disconnect() {}
pub async fn up() -> bool { false }
pub fn hang_up() {}
pub fn remove() {}
