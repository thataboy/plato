mod app;
mod cache_invalidation;
#[cfg(any(feature = "layout-profiling", feature = "prefetch-profiling"))]
mod layout_profile;
#[cfg(all(target_arch = "arm", target_env = "musl"))]
mod kindle;
#[cfg(any(test, all(target_arch = "arm", target_env = "musl")))]
mod voyage_sleep;
#[cfg(any(test, all(target_arch = "arm", target_env = "musl")))]
mod voyage_usb;

use plato_core::anyhow::Error;
use crate::app::run;

fn main() -> Result<(), Error> {
    #[cfg(any(feature = "layout-profiling", feature = "prefetch-profiling"))]
    layout_profile::install();
    #[cfg(all(target_arch = "arm", target_env = "musl"))]
    {
        if std::env::var_os("PLATO_VOYAGE_SESSION").as_deref() != Some(std::ffi::OsStr::new("1")) {
            plato_core::anyhow::bail!("launch Plato through its KUAL extension");
        }
        let profile = plato_core::device::kindle::current()?;
        if kindle::screen_command(profile)? {
            return Ok(());
        }
    }
    run()?;
    Ok(())
}
