//! The list of native plugins compiled into Zed. Each plugin is an optional
//! dependency behind a cargo feature of the same name, forwarded from the
//! `zed` crate as `plugin-<name>`.

use std::sync::Arc;

use gpui::App;
use native_plugin::NativePlugin;

pub fn init(cx: &mut App) {
    let plugins: Vec<Arc<dyn NativePlugin>> = vec![
        #[cfg(feature = "mesh_viewer")]
        Arc::new(mesh_viewer::MeshViewerPlugin),
        #[cfg(feature = "openscad")]
        Arc::new(openscad::OpenScadPlugin),
    ];
    native_plugin::init(plugins, cx);
}
