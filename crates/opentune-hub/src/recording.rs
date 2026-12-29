//! # Session recordings
//!
//! One recording at a time for the whole app. While it runs, every driver the
//! registry made writes what it exchanges with the car to one private file
//! (`opentune-driver-replay`); it can be started and stopped under an open
//! connection. The file opens again as the `replay` driver with the file name
//! as its port.

pub use opentune_driver_replay::{
    rewind, set_default_timing, take_not_recorded, Info, Recording, Status, Timing, DRIVER_ID,
    EXTENSION, PRIVACY_NOTE,
};
use opentune_driver_replay::{Recorder, Slot};
use std::path::Path;
use std::sync::OnceLock;

/// Where the running recorder lives; every driver of
/// [`registry`](crate::drivers::registry) looks here.
pub(crate) fn slot() -> &'static Slot {
    static SLOT: OnceLock<Slot> = OnceLock::new();
    SLOT.get_or_init(Slot::new)
}

/// Start recording to `path` (an existing recording is continued). The caller
/// shows [`PRIVACY_NOTE`]. `app` names the program in the file.
pub fn start(path: &Path, app: &str) -> Result<(), String> {
    if let Some(s) = status() {
        if s.error.is_none() {
            return Err(format!("already recording to {}", s.path.display()));
        }
    }
    if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    let rec = Recorder::start(path, app, None).map_err(|e| format!("cannot record: {e}"))?;
    slot().set(rec);
    Ok(())
}

/// The running recording. One that ended by itself (a full disk) stays here,
/// with its reason in [`Status::error`], until [`stop`].
pub fn status() -> Option<Status> {
    slot().get().map(|r| r.status())
}

/// Stop recording and finish the file.
pub fn stop() -> Option<Status> {
    slot().take().map(|r| r.finish())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::adapter::{AdapterHub, Addr, ConnKey};
    use opentune_core::RawDiag;

    /// Recording is switched on under the hub's open connection; the file then
    /// answers through the same hub, and refuses what would change a car.
    #[test]
    fn the_hub_records_and_replays() {
        let dir = std::env::temp_dir().join(format!("ot-hub-rec-{}", std::process::id()));
        let path = dir.join("visit").join("car.otrec");
        let addr = Addr {
            tx_id: 0x7E0,
            rx_id: 0x7E8,
        };
        let key = |driver: &str, port: &str| ConnKey::new(driver, Some(port), None, None, addr);
        let read = |hub: &AdapterHub, key: ConnKey, req: &'static [u8]| {
            hub.run("test", move |s| s.with_diag(&key, 200, |d| d.request(req)))
        };
        let hub = AdapterHub::with_registry();
        let car = key("vcar", "demo@hub-rec");
        read(&hub, car.clone(), &[0x22, 0xF1, 0x90]).unwrap();
        start(&path, "test").unwrap();
        assert!(start(&path, "test").unwrap_err().contains("already"));
        let want = read(&hub, car.clone(), &[0x22, 0xF1, 0x90]).unwrap();
        let st = stop().unwrap();
        assert_eq!((st.exchanges, st.error), (1, None));
        assert!(status().is_none());

        let tape = key(DRIVER_ID, path.to_str().unwrap());
        for _ in 0..3 {
            let got = read(&hub, tape.clone(), &[0x22, 0xF1, 0x90]).unwrap();
            assert_eq!(got, want);
        }
        let e = read(&hub, tape.clone(), &[0x22, 0xF1, 0x91]).unwrap_err();
        assert!(e.contains("not in this recording"), "{e}");
        let e = read(&hub, tape, &[0x14, 0xFF, 0xFF, 0xFF]).unwrap_err();
        assert!(e.contains("read-only"), "{e}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
