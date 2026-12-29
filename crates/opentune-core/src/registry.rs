//! Runtime registry of available interface drivers, populated by the app.
use crate::interface::Interface;

/// A factory for one interface driver.
pub struct DriverEntry {
    pub id: &'static str,
    pub display_name: &'static str,
    pub make: Box<dyn Fn() -> Box<dyn Interface> + Send + Sync>,
}

/// Id of the driver that plays a session recording back
/// (`crates/drivers/replay`). It stands in for any adapter, so the checks for
/// "can this cable carry TP2.0 / the K-line" admit it by name.
pub const REPLAY_DRIVER: &str = "replay";

/// Wraps every driver a [`Registry`] makes (a session recorder).
pub type DriverWrap = Box<dyn Fn(Box<dyn Interface>) -> Box<dyn Interface> + Send + Sync>;

/// A set of drivers the application knows how to construct.
#[derive(Default)]
pub struct Registry {
    entries: Vec<DriverEntry>,
    wrap: Option<DriverWrap>,
}

impl Registry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn register<F>(&mut self, id: &'static str, display_name: &'static str, make: F)
    where
        F: Fn() -> Box<dyn Interface> + Send + Sync + 'static,
    {
        self.entries.push(DriverEntry {
            id,
            display_name,
            make: Box::new(make),
        });
    }

    pub fn list(&self) -> &[DriverEntry] {
        &self.entries
    }

    pub fn ids(&self) -> impl Iterator<Item = &'static str> + '_ {
        self.entries.iter().map(|e| e.id)
    }

    /// Construct driver `id`, inside the wrapper when one is set.
    pub fn make(&self, id: &str) -> Option<Box<dyn Interface>> {
        let drv = (self.entries.iter().find(|e| e.id == id)?.make)();
        Some(match &self.wrap {
            Some(w) => w(drv),
            None => drv,
        })
    }

    /// Put every driver made from now on inside `wrap`.
    pub fn set_wrap(&mut self, wrap: DriverWrap) {
        self.wrap = Some(wrap);
    }
}
