use std::collections::BTreeSet;
use std::fs;
use std::io;
use std::path::PathBuf;

#[cfg(unix)]
use std::os::unix::fs::{symlink as symlink_dir, symlink as symlink_file};
#[cfg(windows)]
use std::os::windows::fs::{symlink_dir, symlink_file};

use proptest::prelude::*;
use proptest::test_runner::{RngSeed, TestCaseResult};

use super::{ReadError, ReadOnlyFs, sha256};

const FILE_NAME: &str = r"f[a-z0-9]{1,8}\.txt";
const DIR_NAME: &str = "d[a-z0-9]{1,5}";
const SENTINEL: &[u8] = b"outside workspace\n";
const FOUR_MIB: u64 = 4 * 1024 * 1024;
const DIRECTORY_DEPTH: usize = 32;

struct Workspace {
    _temp: tempfile::TempDir,
    root: PathBuf,
    sentinel: PathBuf,
}

impl Workspace {
    fn with_sentinel(file_name: &str) -> Self {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("workspace");
        let outside = temp.path().join("outside");
        fs::create_dir(&root).unwrap();
        fs::create_dir(&outside).unwrap();
        let sentinel = outside.join(file_name);
        fs::write(&sentinel, SENTINEL).unwrap();
        Self {
            _temp: temp,
            root,
            sentinel,
        }
    }
}

fn assert_unsafe(reader: &mut ReadOnlyFs, path: &str) -> TestCaseResult {
    let read = reader.read(path);
    prop_assert!(matches!(read, Err(ReadError::UnsafePath(_))), "{read:?}");
    let exists = reader.exists(path);
    prop_assert!(
        matches!(exists, Err(ReadError::UnsafePath(_))),
        "{exists:?}"
    );
    Ok(())
}

#[cfg(any(unix, windows))]
fn symlink_created(result: io::Result<()>) -> bool {
    match result {
        Ok(()) => true,
        #[cfg(windows)]
        Err(error) if error.kind() == io::ErrorKind::PermissionDenied => {
            static REPORTED_SKIP: std::sync::Once = std::sync::Once::new();
            REPORTED_SKIP
                .call_once(|| eprintln!("Skipping denied Windows fixture symlinks: {error}"));
            false
        }
        Err(error) => panic!("creating a fixture symlink failed: {error}"),
    }
}

proptest! {
    #![proptest_config(ProptestConfig {
        cases: 128,
        rng_seed: RngSeed::Fixed(0x7472_6163_656a_6974),
        ..ProptestConfig::default()
    })]

    #[test]
    fn reads_and_records_valid_relative_paths(
        dirs in prop::collection::vec(DIR_NAME, 0..4),
        file in FILE_NAME,
        text in "[a-z0-9é漢 ]{0,32}",
    ) {
        let root = tempfile::tempdir().unwrap();
        let mut parts = dirs;
        parts.push(file);
        let path = parts.join("/");
        let disk_path = root.path().join(&path);
        fs::create_dir_all(disk_path.parent().unwrap()).unwrap();
        fs::write(disk_path, text.as_bytes()).unwrap();
        let mut reader = ReadOnlyFs::open(root.path()).unwrap();

        prop_assert!(!reader.exists("missing.txt").unwrap());
        prop_assert!(reader.exists(&path).unwrap());
        // Backslash is a native separator on Windows and a filename character on Unix.
        #[cfg(windows)]
        {
            let native_path = path.replace('/', "\\");
            prop_assert!(reader.exists(&native_path).unwrap());
            prop_assert_eq!(reader.read_untracked(&native_path).unwrap(), text.as_str());
            prop_assert_eq!(reader.bytes_read(), 0);
            prop_assert!(reader.read_set().is_empty());
        }
        prop_assert_eq!(reader.read(&path).unwrap(), text.as_str());
        prop_assert_eq!(reader.bytes_read(), text.len() as u64);
        prop_assert_eq!(reader.read_set().len(), 1);
        let digest = sha256(text.as_bytes());
        prop_assert_eq!(reader.read_set().get(&path), Some(&digest));
    }

    #[test]
    fn rejects_unsafe_path_syntax(dir in DIR_NAME, file in FILE_NAME) {
        let fixture = Workspace::with_sentinel(&file);
        fs::create_dir(fixture.root.join(&dir)).unwrap();
        let local_path = format!("{dir}/{file}");
        fs::write(fixture.root.join(&local_path), b"inside").unwrap();
        let mut reader = ReadOnlyFs::open(&fixture.root).unwrap();

        // The lexical restrictions apply on both platforms, regardless of how the OS parses them.
        for path in [
            format!("../outside/{file}"),
            format!(r"..\outside\{file}"),
            format!(r"{dir}/..\../outside/{file}"),
            fixture.sentinel.to_str().unwrap().into(),
            format!("/outside/{file}"),
            format!(r"C:\outside\{file}"),
            format!("C:{file}"),
            format!(r"\\fixture\share\{file}"),
            format!("{local_path}:stream"),
            format!("{local_path}\0{file}"),
            String::new(),
        ] {
            assert_unsafe(&mut reader, &path)?;
        }
        prop_assert_eq!(fs::read(&fixture.sentinel).unwrap(), SENTINEL);
        prop_assert_eq!(reader.bytes_read(), 0);
        prop_assert!(reader.read_set().is_empty());
        prop_assert_eq!(reader.read(&local_path).unwrap(), "inside");
    }

    #[cfg(any(unix, windows))]
    #[test]
    fn rejects_static_file_and_directory_symlinks(dir in DIR_NAME, file in FILE_NAME) {
        let fixture = Workspace::with_sentinel(&file);
        let local_dir = fixture.root.join(&dir);
        fs::create_dir(&local_dir).unwrap();
        fs::write(local_dir.join(&file), b"inside").unwrap();
        let mut reader = ReadOnlyFs::open(&fixture.root).unwrap();

        if symlink_created(symlink_file(&fixture.sentinel, fixture.root.join(&file))) {
            assert_unsafe(&mut reader, &file)?;
            let glob = reader.glob(std::slice::from_ref(&file));
            prop_assert!(matches!(glob, Err(ReadError::UnsafePath(_))), "{glob:?}");
        }
        let outside = fixture.sentinel.parent().unwrap();
        for (name, target) in [("outside-link", outside), ("inside-link", local_dir.as_path())] {
            if symlink_created(symlink_dir(target, fixture.root.join(name))) {
                assert_unsafe(&mut reader, &format!("{name}/{file}"))?;
                #[cfg(windows)]
                assert_unsafe(&mut reader, &format!(r"{name}\{file}"))?;
                let glob = reader.glob_directories(name, true);
                prop_assert!(matches!(glob, Err(ReadError::UnsafePath(_))), "{glob:?}");
            }
        }
        prop_assert_eq!(fs::read(&fixture.sentinel).unwrap(), SENTINEL);
        prop_assert_eq!(reader.bytes_read(), 0);
        prop_assert!(reader.read_set().is_empty());
        prop_assert_eq!(reader.read(&format!("{dir}/{file}")).unwrap(), "inside");
    }

    #[test]
    fn caps_large_caller_limits_at_four_mib(file in FILE_NAME, delta in 0u64..1024) {
        let root = tempfile::tempdir().unwrap();
        let on_disk = fs::File::create(root.path().join(&file)).unwrap();
        let mut reader = ReadOnlyFs::open(root.path()).unwrap();
        on_disk.set_len(FOUR_MIB).unwrap();

        let contents = reader.read_with_limit(&file, u64::MAX - delta, false).unwrap();
        prop_assert_eq!(contents.len() as u64, FOUR_MIB);
        prop_assert!(contents.bytes().all(|byte| byte == 0));
        on_disk.set_len(FOUR_MIB + 1).unwrap();

        for limit in [u64::MAX, usize::MAX as u64, u64::MAX - delta] {
            let read = reader.read_with_limit(&file, limit, true);
            prop_assert!(matches!(read, Err(ReadError::TooLarge(_, FOUR_MIB))), "{read:?}");
        }
        let read = reader.read(&file);
        prop_assert!(matches!(read, Err(ReadError::TooLarge(_, FOUR_MIB))), "{read:?}");
        prop_assert_eq!(reader.bytes_read(), 0);
        prop_assert!(reader.read_set().is_empty());
    }

    #[test]
    fn rejects_invalid_utf8_without_recording_it(
        file in FILE_NAME,
        prefix in "[a-z0-9 ]{0,16}",
        continuation in 0x80u8..=0xbf,
        suffix in "[a-z0-9 ]{0,16}",
    ) {
        let root = tempfile::tempdir().unwrap();
        let bytes = [prefix.as_bytes(), &[continuation], suffix.as_bytes()].concat();
        fs::write(root.path().join(&file), bytes).unwrap();
        let mut reader = ReadOnlyFs::open(root.path()).unwrap();

        let read = reader.read(&file);
        prop_assert!(matches!(&read, Err(ReadError::Io { path, source })
            if path == &file && source.kind() == io::ErrorKind::InvalidData), "{read:?}");
        prop_assert_eq!(reader.bytes_read(), 0);
        prop_assert!(reader.read_set().is_empty());
    }

    #[test]
    fn bounds_directory_traversal(component in "[a-z]{1,2}", file in FILE_NAME) {
        let root = tempfile::tempdir().unwrap();
        let at_limit = std::iter::repeat_n(component.as_str(), DIRECTORY_DEPTH)
            .collect::<Vec<_>>()
            .join("/");
        let path = format!("{at_limit}/{file}");
        fs::create_dir_all(root.path().join(&at_limit)).unwrap();
        fs::write(root.path().join(&path), b"inside").unwrap();
        let mut reader = ReadOnlyFs::open(root.path()).unwrap();

        let patterns = ["**/*.txt".to_owned()];
        prop_assert_eq!(reader.glob(&patterns).unwrap(), BTreeSet::from([path.clone()]));
        let dirs = reader.glob_directories("**", true).unwrap();
        prop_assert_eq!(dirs.len(), DIRECTORY_DEPTH);
        prop_assert!(dirs.contains(&at_limit));
        let mut budget = 10;
        prop_assert_eq!(reader.read_tracked_bytes(&path, &mut budget).unwrap(), b"inside".as_slice());
        prop_assert_eq!(budget, 4);

        let over_limit = format!("{at_limit}/{component}");
        let over_limit_file = format!("{over_limit}/{file}");
        fs::create_dir(root.path().join(&over_limit)).unwrap();
        fs::write(root.path().join(&over_limit_file), b"deep").unwrap();
        let read_set = reader.read_set().clone();
        let glob = reader.glob(&patterns);
        prop_assert!(matches!(glob, Err(ReadError::UnsafePath(_))), "{glob:?}");
        let dirs = reader.glob_directories("**", true);
        prop_assert!(matches!(dirs, Err(ReadError::UnsafePath(_))), "{dirs:?}");
        let read = reader.read_tracked_bytes(&over_limit_file, &mut budget);
        prop_assert!(matches!(read, Err(ReadError::UnsafePath(_))), "{read:?}");
        prop_assert_eq!(budget, 4);
        prop_assert_eq!(reader.read_set(), &read_set);
    }
}
