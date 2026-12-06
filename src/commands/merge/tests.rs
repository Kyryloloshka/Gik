#[cfg(test)]
mod tests {
    use crate::commands::test_utils::TestEnv;
    use crate::commands::{branch, checkout, commit, merge};
    use std::fs;

    #[test]
    fn test_merge_fast_forward() {
        let env = TestEnv::new();
        let storage = &env.storage;

        // Initial commit on main
        fs::write("f1.txt", "base").unwrap();
        crate::commands::stage::stage(storage, "f1.txt".to_string()).unwrap();
        commit::commit(storage, "c1".to_string(), false, None).unwrap();

        let c1_hash = storage.commits().get_current_head().unwrap().unwrap();

        // Create branch and checkout
        branch::branch(storage, Some("feature".to_string()), false).unwrap();
        checkout::checkout(storage, "feature", false).unwrap();

        // Commit on feature
        fs::write("f1.txt", "feature update").unwrap();
        crate::commands::stage::stage(storage, "f1.txt".to_string()).unwrap();
        commit::commit(storage, "c2".to_string(), false, None).unwrap();

        let c2_hash = storage.commits().get_current_head().unwrap().unwrap();

        // Checkout main
        checkout::checkout(storage, "main", false).unwrap();

        // Merge feature into main
        merge::merge(storage, "feature").unwrap();

        // Assert fast-forwarded
        let current_head = storage.commits().get_current_head().unwrap().unwrap();
        assert_eq!(current_head, c2_hash);
        assert_ne!(current_head, c1_hash);
    }

    #[test]
    fn test_merge_creates_multi_parent_commit() {
        let env = TestEnv::new();
        let storage = &env.storage;

        // Initial commit on main
        fs::write("f1.txt", "base").unwrap();
        crate::commands::stage::stage(storage, "f1.txt".to_string()).unwrap();
        commit::commit(storage, "c1".to_string(), false, None).unwrap();

        // Create feature branch
        branch::branch(storage, Some("feature".to_string()), false).unwrap();

        // Commit on main
        fs::write("f2.txt", "main update").unwrap();
        crate::commands::stage::stage(storage, "f2.txt".to_string()).unwrap();
        commit::commit(storage, "c2".to_string(), false, None).unwrap();
        let main_hash = storage.commits().get_current_head().unwrap().unwrap();

        // Commit on feature
        checkout::checkout(storage, "feature", false).unwrap();
        fs::write("f3.txt", "feature update").unwrap();
        crate::commands::stage::stage(storage, "f3.txt".to_string()).unwrap();
        commit::commit(storage, "c3".to_string(), false, None).unwrap();
        let feature_hash = storage.commits().get_current_head().unwrap().unwrap();

        // Checkout main and merge feature
        checkout::checkout(storage, "main", false).unwrap();
        merge::merge(storage, "feature").unwrap();

        // Verify MERGE_HEAD is cleared (because auto-commit happened)
        assert!(storage.session().get_merge_head().unwrap().is_none());

        // Verify multi-parent commit
        let merge_commit_hash = storage.commits().get_current_head().unwrap().unwrap();
        let meta = storage
            .commits()
            .get_commit_meta(&merge_commit_hash)
            .unwrap()
            .unwrap();

        assert_eq!(meta.parent_hashes.len(), 2);
        assert_eq!(meta.parent_hashes[0], main_hash);
        assert_eq!(meta.parent_hashes[1], feature_hash);
    }

    /// Restores `GIK_MERGE_AST_BIN` on drop.
    struct EnvVarGuard(Option<std::ffi::OsString>);
    impl Drop for EnvVarGuard {
        fn drop(&mut self) {
            match self.0.take() {
                Some(v) => std::env::set_var("GIK_MERGE_AST_BIN", v),
                None => std::env::remove_var("GIK_MERGE_AST_BIN"),
            }
        }
    }

    #[test]
    fn test_merge_ast_both_append_functions_e2e() {
        // Resolve the helper path before TestEnv changes the cwd.
        let exe = if cfg!(windows) {
            "gik-merge-ast.exe"
        } else {
            "gik-merge-ast"
        };
        let helper = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join("debug")
            .join(exe);
        if !helper.is_file() {
            // CI builds the workspace first, so a missing helper there is a bug.
            assert!(
                std::env::var_os("CI").is_none(),
                "{} must be built before tests in CI",
                helper.display()
            );
            eprintln!(
                "skipping: {} not built (cargo build -p gik-merge-ast)",
                helper.display()
            );
            return;
        }
        if !crate::core::mods::is_language_enabled_for_path("lib.rs") {
            eprintln!("skipping: rust is disabled in the user's merge-ast config");
            return;
        }
        let _guard = EnvVarGuard(std::env::var_os("GIK_MERGE_AST_BIN"));
        std::env::set_var("GIK_MERGE_AST_BIN", &helper);

        let env = TestEnv::new();
        let storage = &env.storage;

        fs::write(
            "lib.rs",
            "fn a() {}
",
        )
        .unwrap();
        crate::commands::stage::stage(storage, "lib.rs".to_string()).unwrap();
        commit::commit(storage, "base".to_string(), false, None).unwrap();
        branch::branch(storage, Some("feature".to_string()), false).unwrap();

        // main appends fn c
        fs::write(
            "lib.rs",
            "fn a() {}
fn c() {}
",
        )
        .unwrap();
        crate::commands::stage::stage(storage, "lib.rs".to_string()).unwrap();
        commit::commit(storage, "add c".to_string(), false, None).unwrap();

        // feature appends fn b
        checkout::checkout(storage, "feature", false).unwrap();
        fs::write(
            "lib.rs",
            "fn a() {}
fn b() {}
",
        )
        .unwrap();
        crate::commands::stage::stage(storage, "lib.rs".to_string()).unwrap();
        commit::commit(storage, "add b".to_string(), false, None).unwrap();

        checkout::checkout(storage, "main", false).unwrap();
        merge::merge(storage, "feature").unwrap();

        let merged = fs::read_to_string("lib.rs").unwrap();
        assert!(merged.contains("fn a()"), "{merged}");
        assert!(merged.contains("fn b()"), "{merged}");
        assert!(merged.contains("fn c()"), "{merged}");
        assert!(!merged.contains("<<<<<<<"), "{merged}");
    }

    #[test]
    fn test_merge_scale_theirs_adds_many_files() {
        let env = TestEnv::new();
        let storage = &env.storage;

        fs::write("base.txt", "base").unwrap();
        crate::commands::stage::stage(storage, "base.txt".to_string()).unwrap();
        commit::commit(storage, "c1".to_string(), false, None).unwrap();

        branch::branch(storage, Some("feature".to_string()), false).unwrap();

        fs::write("main_only.txt", "main").unwrap();
        crate::commands::stage::stage(storage, "main_only.txt".to_string()).unwrap();
        commit::commit(storage, "c2".to_string(), false, None).unwrap();

        checkout::checkout(storage, "feature", false).unwrap();
        fs::create_dir_all("many").unwrap();
        for i in 0..300 {
            fs::write(format!("many/f{i}.txt"), format!("content {i}")).unwrap();
        }
        crate::commands::stage::stage(storage, ".".to_string()).unwrap();
        commit::commit(storage, "c3".to_string(), false, None).unwrap();

        checkout::checkout(storage, "main", false).unwrap();
        let start = std::time::Instant::now();
        merge::merge(storage, "feature").unwrap();
        eprintln!("SCALE_MERGE_MS={}", start.elapsed().as_millis());

        assert!(storage.session().get_merge_head().unwrap().is_none());
        let head = storage.commits().get_current_head().unwrap().unwrap();
        let meta = storage.commits().get_commit_meta(&head).unwrap().unwrap();
        let files = crate::core::objects::get_commit_tree_files(storage, &meta.tree_hash).unwrap();
        for i in 0..300 {
            assert!(files.contains_key(&format!("many/f{i}.txt")));
        }
        assert!(files.contains_key("main_only.txt"));
    }

    #[test]
    fn test_has_conflict_markers() {
        use crate::commands::merge::has_conflict_markers as h;
        assert!(h("a\n<<<<<<< HEAD\nx\n=======\ny\n>>>>>>> feature\n"));
        assert!(h("<<<<<<< ours\nx\n||||||| base\n=======\ny\n>>>>>>> theirs"));
        assert!(h("<<<<<<< ours\r\nx\r\n=======\r\ny\r\n>>>>>>> theirs\r\n"));
        assert!(!h("title\n=======\nbody\n"));
        assert!(!h("<<<<<<< HEAD\nx\n=======\ny\n"));
        assert!(!h("let s = \"<<<<<<< HEAD ======= \";\n"));
        assert!(!h("x\n=======\n<<<<<<< a\n>>>>>>> b\n"));
    }
}
