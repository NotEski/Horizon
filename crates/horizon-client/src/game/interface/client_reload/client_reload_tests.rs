use super::*;
use mod_api::{
    ClientReloadContext, ClientReloadListener, ClientReloadListeners, FileToIdConverter,
    Identifier, ReloadApply, ReloadResourceError,
};
use std::{path::PathBuf, sync::Arc};

fn id(value: &str) -> Identifier {
    Identifier::parse(value).unwrap()
}
fn hats() -> FileToIdConverter {
    FileToIdConverter::json("hats").unwrap()
}

/// A listener recording the context it prepared and applying to a shared log.
struct HatListener {
    seen: std::sync::Mutex<Vec<String>>,
    applied: Arc<std::sync::Mutex<Vec<String>>>,
}
impl ClientReloadListener for HatListener {
    fn prepare(
        &self,
        context: &ClientReloadContext,
    ) -> Result<Box<dyn ReloadApply>, ReloadResourceError> {
        let seen: Vec<String> = context
            .list()
            .filter_map(|id| {
                context
                    .read(id)
                    .map(|bytes| format!("{}={}", id, String::from_utf8_lossy(bytes)))
            })
            .collect();
        self.seen.lock().unwrap().extend(seen);
        let applied = self.applied.clone();
        Ok(<dyn ReloadApply>::new(move || {
            applied.lock().unwrap().push("hats".into());
        }))
    }
}

/// A temp root with one asset under `assets/test_mod/hats/`; each test gets
/// its own, so parallel runs write to different folders.
fn root_with_asset(name: &str, bytes: &[u8]) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "horizon-client-reload-{name}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    let asset = dir.join("assets/test_mod/hats/top.json");
    std::fs::create_dir_all(asset.parent().unwrap()).unwrap();
    std::fs::write(asset, bytes).unwrap();
    dir
}

#[test]
fn stage_reads_resolved_asset_bytes_without_a_directory() {
    use horizon_assets::resource_source::{Resource, ResourceSource};
    let source = ResourceSource::indexed(std::collections::BTreeMap::from([(
        "assets/test_mod/hats/top.json".into(),
        Resource::bytes(b"selected".to_vec()),
    )]));
    let applied = Arc::new(std::sync::Mutex::new(Vec::new()));
    let listener = Arc::new(HatListener {
        seen: std::sync::Mutex::new(Vec::new()),
        applied: applied.clone(),
    });
    let mut listeners = <mod_api::ClientListenerRegistry as mod_api::__private::game::ClientReloadListenersOrder>::new();
    listeners
        .add_listener(id("test_mod:hats"), hats(), listener.clone())
        .unwrap();
    let prepared =
        stage_client_reload(&source, listeners, mod_api::__private::ModPhase::World).unwrap();
    assert_eq!(
        listener.seen.lock().unwrap().as_slice(),
        ["test_mod:top=selected"]
    );
    assert!(applied.lock().unwrap().is_empty());
    apply_client_reload(
        &mod_api::__private::PhaseOwner::new(mod_api::__private::ModPhase::World),
        prepared,
    );
    assert_eq!(applied.lock().unwrap().as_slice(), ["hats"]);
}

#[test]
fn stage_reads_the_merged_assets_and_apply_publishes_after_all_prepares() {
    let root = root_with_asset("merged", b"\"top\"");
    let applied = Arc::new(std::sync::Mutex::new(Vec::new()));
    let listener = Arc::new(HatListener {
        seen: std::sync::Mutex::new(Vec::new()),
        applied: applied.clone(),
    });
    let mut listeners = <mod_api::ClientListenerRegistry as mod_api::__private::game::ClientReloadListenersOrder>::new();
    listeners
        .add_listener(id("test_mod:hats"), hats(), listener.clone())
        .unwrap();
    let prepared = stage_client_reload(
        &horizon_assets::resource_source::ResourceSource::directory(root.to_path_buf()),
        listeners,
        mod_api::__private::ModPhase::World,
    )
    .unwrap();
    assert_eq!(
        listener.seen.lock().unwrap().as_slice(),
        ["test_mod:top=\"top\""]
    );
    assert!(applied.lock().unwrap().is_empty(), "nothing published yet");
    apply_client_reload(
        &mod_api::__private::PhaseOwner::new(mod_api::__private::ModPhase::World),
        prepared,
    );
    assert_eq!(applied.lock().unwrap().as_slice(), ["hats"]);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_listener_error_keeps_every_previous_state() {
    struct Failing;
    #[derive(Debug)]
    struct NotAHat;
    impl std::fmt::Display for NotAHat {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            write!(f, "not a hat")
        }
    }
    impl std::error::Error for NotAHat {}
    impl ClientReloadListener for Failing {
        fn prepare(
            &self,
            _: &ClientReloadContext,
        ) -> Result<Box<dyn ReloadApply>, ReloadResourceError> {
            Err(ReloadResourceError::new(id("test_mod:broken"), NotAHat))
        }
    }
    let root = root_with_asset("failing", b"{}");
    let mut listeners = <mod_api::ClientListenerRegistry as mod_api::__private::game::ClientReloadListenersOrder>::new();
    listeners
        .add_listener(id("test_mod:failing"), hats(), Arc::new(Failing))
        .unwrap();
    let Err(error) = stage_client_reload(
        &horizon_assets::resource_source::ResourceSource::directory(root.to_path_buf()),
        listeners,
        mod_api::__private::ModPhase::World,
    ) else {
        panic!("a failing listener stops the whole reload")
    };
    assert_eq!(
        error.to_string(),
        "reload listener test_mod:failing: test_mod:broken: not a hat"
    );
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_converted_file_outside_the_pack_is_absent_not_empty() {
    let root = root_with_asset("absent", b"{}");
    let listener = Arc::new(HatListener {
        seen: std::sync::Mutex::new(Vec::new()),
        applied: Arc::new(std::sync::Mutex::new(Vec::new())),
    });
    let mut listeners = <mod_api::ClientListenerRegistry as mod_api::__private::game::ClientReloadListenersOrder>::new();
    listeners
        .add_listener(id("test_mod:hats"), hats(), listener.clone())
        .unwrap();
    stage_client_reload(
        &horizon_assets::resource_source::ResourceSource::directory(root.to_path_buf()),
        listeners,
        mod_api::__private::ModPhase::World,
    )
    .unwrap();
    assert_eq!(
        listener.seen.lock().unwrap().as_slice(),
        ["test_mod:top={}"],
        "the staged root holds only the merged asset"
    );
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn resolved_ui_resources_do_not_restore_a_filtered_panorama_face() {
    use horizon_assets::resource_source::{Resource, ResourceSource};
    struct Scratch(PathBuf);
    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    let scratch = Scratch(std::env::temp_dir().join(format!(
            "horizon-ui-filter-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        )));
    let folder = scratch
        .0
        .join("assets/minecraft/textures/gui/title/background");
    std::fs::create_dir_all(&folder).unwrap();
    let base = ResourceSource::directory(scratch.0.clone());
    let mut files = std::collections::BTreeMap::new();
    for face in 0..6 {
        let name = format!("assets/minecraft/textures/gui/title/background/panorama_{face}.png");
        let mut png =
            png::Encoder::new(std::fs::File::create(scratch.0.join(&name)).unwrap(), 1, 1);
        png.set_color(png::ColorType::Rgba);
        png.set_depth(png::BitDepth::Eight);
        png.write_header()
            .unwrap()
            .write_image_data(&[200, 30, 40, 255])
            .unwrap();
        // The resolved selection hides face 1 even though the base directory has it.
        if face != 1 {
            files.insert(name.clone(), Resource::file(base.clone(), name));
        }
    }
    assert!(base.contains("assets/minecraft/textures/gui/title/background/panorama_1.png"));
    let gui = crate::game::UiResources::load(&ResourceSource::indexed(files)).unwrap();
    assert_eq!(gui.panorama.texels(), [96, 110, 111, 255].repeat(6));
}

