use deshcmd_viewer_host::{Catalog, TARGET, native::*};
use serde_json::json;
use std::{cell::Cell, env, fs, path::Path, process::Command};

#[test]
fn opens_independently_built_cdylib_and_validates_calls() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let src = root.join("src");
    fs::create_dir(&src).unwrap();
    fs::write(src.join("lib.rs"), include_str!("fixtures/viewer.rs")).unwrap();
    let sdk = Path::new(env!("CARGO_MANIFEST_DIR")).join("../deshcmd-viewer-sdk");
    fs::write(
        root.join("Cargo.toml"),
        format!(
            "[workspace]\n[package]\nname = \"viewer_fixture\"\nversion = \"0.0.0\"\nedition = \"2024\"\n[lib]\ncrate-type = [\"cdylib\"]\n[dependencies]\ndeshcmd-viewer-sdk = {{ path = {} }}\n",
            serde_json::to_string(&sdk).unwrap(),
        ),
    ).unwrap();
    let build = Command::new(env!("CARGO"))
        .args(["build", "--offline", "--target", TARGET])
        .arg("--target-dir")
        .arg(root.join("build"))
        .current_dir(root)
        .output()
        .unwrap();
    assert!(
        build.status.success(),
        "{}",
        String::from_utf8_lossy(&build.stderr)
    );

    let plugins = root.join("plugins");
    let dir = plugins.join("test.viewer");
    fs::create_dir_all(&dir).unwrap();
    let filename = format!(
        "{}viewer_fixture{}",
        env::consts::DLL_PREFIX,
        env::consts::DLL_SUFFIX
    );
    fs::copy(
        root.join("build")
            .join(TARGET)
            .join("debug")
            .join(&filename),
        dir.join(&filename),
    )
    .unwrap();
    fs::write(
        dir.join("plugin.json"),
        json!({
            "schema": 1, "id": "test.viewer", "version": "1.0.0", "abi_major": 1,
            "libraries": {(TARGET): filename}, "extensions": ["md"],
            "views": ["document.v1", "surface.v1"], "prefetch": "nearby",
        })
        .to_string(),
    )
    .unwrap();

    let scan = || {
        Catalog::scan(std::slice::from_ref(&plugins))
            .packages
            .remove(0)
    };
    let before = scan();
    fs::write(dir.join("dependency"), "new contents").unwrap();
    // SAFETY: Fixture code is built from the test source above.
    assert!(matches!(
        unsafe { NativeViewer::load(&before, &before.fingerprint) },
        Err(LoadError::ApprovalChanged)
    ));
    let package = scan();
    let checks = Cell::new(0);
    // SAFETY: The approved test fixture is trusted. Cancel at the final checkpoint.
    assert!(matches!(
        unsafe {
            NativeViewer::load_cancellable(&package, &package.fingerprint, &|| {
                checks.set(checks.get() + 1);
                checks.get() == 4
            })
        },
        Err(LoadError::Cancelled)
    ));
    assert_eq!(checks.get(), 4);
    // SAFETY: Same fixture, with the current fingerprint explicitly approved.
    let viewer = unsafe { NativeViewer::load(&package, &package.fingerprint) }.unwrap();
    // SAFETY: Loading the same approved package must reuse its one-shot query.
    let second = unsafe { NativeViewer::load(&package, &package.fingerprint) }.unwrap();
    #[cfg(target_os = "linux")]
    {
        let alias_root = root.join("alias");
        let alias_dir = alias_root.join("test.viewer");
        fs::create_dir_all(&alias_dir).unwrap();
        fs::copy(dir.join("plugin.json"), alias_dir.join("plugin.json")).unwrap();
        fs::hard_link(&package.library, alias_dir.join(&filename)).unwrap();
        let alias = Catalog::scan(&[alias_root]).packages.remove(0);
        // SAFETY: The alias refers to the same trusted fixture binary.
        assert!(matches!(
            unsafe { NativeViewer::load(&alias, &alias.fingerprint) },
            Err(LoadError::LibraryAlias)
        ));
    }
    assert!(viewer.supports_prefetch());
    assert!(viewer.supports_sessions());
    let file = root.join("résumé.md");
    let mut request = PreviewRequest {
        path: &file,
        revision: 0,
        width: 16,
        height: 16,
        scale_milli: 1000,
        max_bytes: 4096,
        cancelled: &|| false,
    };
    assert_eq!(
        viewer.prepare(&request),
        Ok(Snapshot::Document(vec![Block {
            kind: BlockKind::Heading,
            runs: Vec::new(),
            text: "résumé.md".into(),
        }]))
    );
    assert_eq!(
        viewer.prefetch(&request),
        Ok(Snapshot::Document(vec![Block {
            kind: BlockKind::Paragraph,
            runs: Vec::new(),
            text: "warmed".into(),
        }]))
    );
    request.revision = 8;
    let Snapshot::StyledDocument { style, blocks } = viewer.prepare(&request).unwrap() else {
        panic!("expected a styled document");
    };
    assert_eq!(style.font_size, Some(18));
    assert_eq!(style.margins, Some([6, 9]));
    assert_eq!(blocks.len(), 1);
    assert_eq!(blocks[0].text, "styled");
    let style_len = r#"{"version":1,"font_size":18,"margins":[6,9]}"#.len();
    request.max_bytes =
        2 * abi::DOCUMENT_BLOCK_BYTES + (style_len + size_of::<TextRun>() + "styled".len()) as u64;
    assert!(viewer.prepare(&request).is_ok());
    request.max_bytes -= 1;
    assert_eq!(viewer.prepare(&request), Err(PreviewError::Limit));
    request.revision = 0;
    request.max_bytes = 1;
    assert_eq!(viewer.prepare(&request), Err(PreviewError::Limit));
    request.max_bytes = 4096;
    request.revision = 2;
    assert_eq!(viewer.prepare(&request), Err(PreviewError::Plugin));
    request.revision = 3;
    assert_eq!(
        viewer.prepare(&request),
        Ok(Snapshot::Surface {
            width: 1,
            height: 1,
            stride: 4,
            rgba: vec![10, 20, 30, 255],
            page: None,
        })
    );
    request.revision = 4;
    assert_eq!(viewer.prepare(&request), Err(PreviewError::Unsupported));
    let polls = Cell::new(0);
    let cancel_in_plugin = || {
        polls.set(polls.get() + 1);
        polls.get() >= 3
    };
    let cancel_request = PreviewRequest {
        revision: 5,
        cancelled: &cancel_in_plugin,
        ..request
    };
    assert_eq!(
        viewer.prepare(&cancel_request),
        Err(PreviewError::Cancelled)
    );
    assert_eq!(polls.get(), 4);
    {
        let mut session = viewer.open(&request).unwrap();
        assert_eq!(
            session.step(&request, ViewerEvent::Action { id: 1, value: 42 }),
            Ok(Snapshot::Document(vec![Block {
                kind: BlockKind::Paragraph,
                runs: Vec::new(),
                text: "42".into()
            }]))
        );
        assert!(!file.exists());
    }
    assert_eq!(fs::read(&file).unwrap(), b"closed");

    request.max_bytes = 1024 * 1024;
    request.revision = 6;
    assert!(
        matches!(viewer.prepare(&request), Ok(Snapshot::Document(blocks))
        if blocks[0].text.len() == 512 * 1024 - 32)
    );
    request.revision = 7;
    assert_eq!(viewer.prepare(&request), Err(PreviewError::Limit));

    request.revision = 1;
    assert_eq!(viewer.prepare(&request), Err(PreviewError::InvalidOutput));
    assert_eq!(second.prefetch(&request), Err(PreviewError::InvalidOutput));

    fs::write(dir.join("dependency"), "updated again").unwrap();
    let changed = scan();
    // SAFETY: The fixture is trusted. The loader must require a restart here.
    assert!(matches!(
        unsafe { NativeViewer::load(&changed, &changed.fingerprint) },
        Err(LoadError::RestartRequired)
    ));
}

#[cfg(target_os = "linux")]
#[test]
fn refuses_an_elf_viewer_with_a_private_dynamic_dependency() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let dir = root.join("test.viewer");
    fs::create_dir(&dir).unwrap();
    fs::write(dir.join("helper.c"), "int help(void) { return 42; }").unwrap();
    fs::write(
        dir.join("viewer.c"),
        r#"
        #include <stdio.h>
        extern int help(void);
        __attribute__((constructor))
        static void init(void) {
            if (help() == 42) {
                FILE *marker = fopen("plugin-initialized", "w");
                if (marker) fclose(marker);
            }
        }
    "#
        .replace(
            "plugin-initialized",
            &dir.join("plugin-initialized").display().to_string(),
        ),
    )
    .unwrap();
    let cc = |args: &[&str]| {
        let output = Command::new("cc")
            .args(args)
            .current_dir(&dir)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    };
    cc(&[
        "-shared",
        "-fPIC",
        "-Wl,-soname,libhelper.so",
        "-o",
        "libhelper.so",
        "helper.c",
    ]);
    cc(&[
        "-shared",
        "-fPIC",
        "-Wl,-rpath,$ORIGIN",
        "-o",
        "viewer.so",
        "viewer.c",
        "-L.",
        "-lhelper",
    ]);
    fs::write(
        dir.join("plugin.json"),
        json!({
            "schema": 1, "id": "test.viewer", "version": "1", "abi_major": 1,
            "libraries": {(TARGET): "viewer.so"}, "extensions": ["md"], "views": ["document.v1"],
        })
        .to_string(),
    )
    .unwrap();
    let package = Catalog::scan(&[root.to_owned()]).packages.remove(0);
    // SAFETY: Fixtures are built from the test sources above.
    let result = unsafe { NativeViewer::load(&package, &package.fingerprint) };
    assert!(
        matches!(result, Err(LoadError::Dependencies(reason)) if reason.contains("libhelper.so"))
    );
    assert!(!dir.join("plugin-initialized").exists());
}
