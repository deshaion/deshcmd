use super::{Key, SPECULATIVE_BYTES};
use deshcmd_engine::read_pool::Cancellation;
use deshcmd_viewer_host::{
    Package, Prefetch,
    native::{LoadError, NativeViewer, PreviewError, PreviewRequest, Snapshot, ViewerSession},
};
use std::{
    hash::{DefaultHasher, Hash, Hasher},
    path::PathBuf,
    sync::{Arc, OnceLock},
};

pub(super) const FOREGROUND_BYTES: u64 = 16 * 1024 * 1024;
type LoadedViewer = Arc<OnceLock<Result<NativeViewer, LoadError>>>;
type DecodePlugin = dyn Fn(&Key, bool, &Cancellation) -> Result<Snapshot, String> + Send + Sync;

pub(crate) struct Provider {
    pub(super) native: Option<LoadedViewer>,
    pub(super) identity: Option<(PathBuf, String)>,
    pub(super) nearby: Box<dyn Fn() -> bool + Send + Sync>,
    pub(super) decode: Box<DecodePlugin>,
}

impl Provider {
    pub(super) fn open(&self, request: &PreviewRequest<'_>) -> Result<ViewerSession, String> {
        let viewer = self
            .native
            .as_ref()
            .and_then(|native| native.get())
            .and_then(|loaded| loaded.as_ref().ok())
            .ok_or_else(|| "The interactive viewer is unavailable.".to_string())?;
        viewer
            .open(request)
            .map_err(|error| preview_notice(error, false))
    }

    pub(crate) unsafe fn native(package: Package) -> Self {
        let nearby = package.prefetch == Prefetch::Nearby;
        let viewer = Arc::<OnceLock<Result<NativeViewer, LoadError>>>::default();
        let capability = Arc::clone(&viewer);
        Self {
            native: Some(viewer.clone()),
            identity: Some((package.directory.clone(), package.fingerprint.clone())),
            nearby: Box::new(move || {
                nearby
                    && capability.get().is_some_and(|viewer| {
                        viewer.as_ref().is_ok_and(NativeViewer::supports_prefetch)
                    })
            }),
            decode: Box::new(move |key, speculative, cancel| {
                if cancel.cancelled() {
                    return Err(String::new());
                }
                if !key.path.metadata().is_ok_and(|metadata| metadata.is_file()) {
                    return Err(String::new());
                }
                if viewer.get().is_none() && !speculative {
                    // SAFETY: Saved approval matches the canonical location and fingerprint.
                    let result = unsafe {
                        NativeViewer::load_cancellable(&package, &package.fingerprint, &|| {
                            cancel.cancelled()
                        })
                    };
                    if matches!(result, Err(LoadError::Cancelled)) {
                        return Err(String::new());
                    }
                    let _ = viewer.set(result);
                }
                let viewer = viewer
                    .get()
                    .ok_or_else(String::new)?
                    .as_ref()
                    .map_err(load_notice)?;
                let cancelled = || cancel.cancelled();
                let request = request(
                    key,
                    (key.pixels, key.pixels),
                    1000,
                    if speculative {
                        SPECULATIVE_BYTES as u64
                    } else {
                        FOREGROUND_BYTES
                    },
                    &cancelled,
                );
                let result = if speculative {
                    viewer.prefetch(&request)
                } else {
                    viewer.prepare(&request)
                };
                result.map_err(|error| preview_notice(error, speculative))
            }),
        }
    }
}

pub(super) fn request<'a>(
    key: &'a Key,
    (width, height): (u32, u32),
    scale_milli: u32,
    max_bytes: u64,
    cancelled: &'a dyn Fn() -> bool,
) -> PreviewRequest<'a> {
    let mut revision = DefaultHasher::new();
    key.revision.hash(&mut revision);
    key.plugin_refresh.hash(&mut revision);
    PreviewRequest {
        path: &key.path,
        revision: revision.finish(),
        width,
        height,
        scale_milli,
        max_bytes,
        cancelled,
    }
}

pub(super) fn preview_notice(error: PreviewError, speculative: bool) -> String {
    if speculative {
        return String::new();
    }
    match error {
        PreviewError::Skip | PreviewError::Unsupported => {
            "The configured viewer declined this file.".into()
        }
        PreviewError::Cancelled => String::new(),
        PreviewError::Limit => "Plugin preview exceeds its output limit.".into(),
        PreviewError::Plugin => "Plugin could not preview this file.".into(),
        PreviewError::InvalidOutput => {
            "Plugin returned invalid output and was disabled for this run.".into()
        }
    }
}

fn load_notice(error: &LoadError) -> String {
    match error {
        LoadError::Cancelled => String::new(),
        LoadError::ApprovalChanged => {
            "Plugin package changed. Rescan and approve it in Settings.".into()
        }
        LoadError::RestartRequired => "Restart DeshCmd to use the updated plugin.".into(),
        LoadError::LibraryAlias => {
            "This plugin library is already loaded from another location.".into()
        }
        LoadError::Io(detail) | LoadError::Library(detail) | LoadError::Dependencies(detail) => {
            format!("Could not load plugin. {detail}")
        }
        LoadError::Incompatible(detail) => format!("Incompatible viewer plugin. {detail}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cold_native_provider_is_ineligible_for_prediction() {
        let package = Package {
            id: "test.viewer".into(),
            version: "1".into(),
            directory: PathBuf::from("unused"),
            library: PathBuf::from("unused/unused"),
            extensions: vec!["qvdemo".into()],
            views: vec!["document.v1".into()],
            prefetch: Prefetch::Nearby,
            fingerprint: "unused".into(),
        };
        // SAFETY: This test only inspects scheduling capability without loading.
        let provider = unsafe { Provider::native(package) };
        assert!(!(provider.nearby)());
    }

    #[test]
    fn unsupported_is_reported_only_for_foreground_work() {
        assert!(!preview_notice(PreviewError::Unsupported, false).is_empty());
        assert!(preview_notice(PreviewError::Unsupported, true).is_empty());
    }
}
