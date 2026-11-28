use engine::{
    build_central_directory_and_eocd, build_local_header_and_payload, compress_tar_gz,
    compute_crc32, compute_sha256, encode_deflate, extract_tar_gz, extract_zip, DeletePolicy,
    OperationMode, SafetyPolicy,
};
use std::collections::BTreeMap;
use std::path::Path;
use std::process::Command;
use storage::{DirOutput, FileJournal, FileSourceManager, FileStorage};

fn collect_tree_hashes(root: &Path) -> BTreeMap<String, [u8; 32]> {
    fn walk(dir: &Path, base: &Path, map: &mut BTreeMap<String, [u8; 32]>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let entry = entry.unwrap();
            let p = entry.path();
            if p.is_dir() {
                walk(&p, base, map);
            } else if p.is_file() {
                let rel = p
                    .strip_prefix(base)
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/");
                let bytes = std::fs::read(&p).unwrap();
                map.insert(rel, compute_sha256(&bytes));
            }
        }
    }
    let mut map = BTreeMap::new();
    walk(root, root, &mut map);
    map
}

fn make_zip_bytes(entries: &[(&str, &[u8], bool)]) -> Vec<u8> {
    let mut archive = Vec::new();
    let mut build_infos = Vec::new();
    for &(name, data, deflate) in entries {
        let crc = compute_crc32(data);
        let (method, payload) = if deflate {
            (8u16, encode_deflate(data, 6).unwrap())
        } else {
            (0u16, data.to_vec())
        };
        let off = archive.len() as u64;
        let blob = build_local_header_and_payload(name, method, crc, &payload, data.len() as u64);
        archive.extend_from_slice(&blob);
        build_infos.push(engine::zip::ZipEntryBuildInfo {
            name: name.to_string(),
            compression_method: method,
            crc32: crc,
            compressed_size: payload.len() as u64,
            uncompressed_size: data.len() as u64,
            local_header_offset: off,
        });
    }
    let cd_off = archive.len() as u64;
    archive.extend_from_slice(&build_central_directory_and_eocd(&build_infos, cd_off));
    archive
}

fn has_bsdtar_libarchive() -> bool {
    Command::new("tar")
        .arg("--version")
        .output()
        .map(|o| o.status.success() && String::from_utf8_lossy(&o.stdout).contains("libarchive"))
        .unwrap_or(false)
}

fn find_7z() -> Option<&'static str> {
    ["7z", "7zz", "C:\\Program Files\\7-Zip\\7z.exe"]
        .into_iter()
        .find(|&bin| {
            Command::new(bin)
                .arg("--help")
                .output()
                .map(|o| o.status.success())
                .unwrap_or(false)
        })
}

#[test]
fn differential_zip_extract_fold_vs_libarchive_and_7z() {
    let dir = tempfile::tempdir().unwrap();
    let zip_path = dir.path().join("diff_test.zip");

    let binary_blob: Vec<u8> = (0..=255u8).cycle().take(8192).collect();
    let entries: Vec<(&str, &[u8], bool)> = vec![
        ("hello.txt", b"Hello from Fold differential suite!", true),
        ("nested/dir/stored.bin", &binary_blob, false),
        ("nested/empty.txt", b"", false),
        ("utf8_café.txt", "Café ☕ UTF-8 payload".as_bytes(), true),
    ];

    std::fs::write(&zip_path, make_zip_bytes(&entries)).unwrap();

    // 1. Extract with Fold (Safe mode so archive stays intact for other extractors)
    let fold_out = dir.path().join("fold_out");
    std::fs::create_dir_all(&fold_out).unwrap();
    {
        let mut storage = FileStorage::open(&zip_path).unwrap();
        let mut output = DirOutput::new(fold_out.clone());
        let mut journal = FileJournal::open_or_create(&dir.path().join("j.fold-journal")).unwrap();
        extract_zip(
            &mut storage,
            &mut output,
            &mut journal,
            OperationMode::Safe,
            &SafetyPolicy::default(),
            None,
            false,
            None,
            None,
        )
        .unwrap();
    }
    let fold_hashes = collect_tree_hashes(&fold_out);
    assert_eq!(fold_hashes.len(), 4);

    let mut compared_external = 0usize;

    // 2. Compare against libarchive (bsdtar)
    if has_bsdtar_libarchive() {
        let libarchive_out = dir.path().join("libarchive_out");
        std::fs::create_dir_all(&libarchive_out).unwrap();
        let status = Command::new("tar")
            .arg("-xf")
            .arg(&zip_path)
            .arg("-C")
            .arg(&libarchive_out)
            .status()
            .unwrap();
        assert!(
            status.success(),
            "bsdtar/libarchive failed to extract Fold ZIP"
        );
        let la_hashes = collect_tree_hashes(&libarchive_out);
        assert_eq!(fold_hashes, la_hashes, "Fold vs libarchive hash mismatch!");
        compared_external += 1;
    }

    // 3. Compare against 7-Zip if installed (preinstalled on GitHub Actions Windows & Ubuntu runners)
    if let Some(z7) = find_7z() {
        let z7_out = dir.path().join("7z_out");
        std::fs::create_dir_all(&z7_out).unwrap();
        let status = Command::new(z7)
            .arg("x")
            .arg("-y")
            .arg(format!("-o{}", z7_out.display()))
            .arg(&zip_path)
            .status()
            .unwrap();
        assert!(status.success(), "7-Zip failed to extract Fold ZIP");
        let z7_hashes = collect_tree_hashes(&z7_out);
        assert_eq!(fold_hashes, z7_hashes, "Fold vs 7-Zip hash mismatch!");
        compared_external += 1;
    }

    // 4. Compare against Python zipfile (universal fallback on Linux/Windows)
    if let Ok(py_out_status) = Command::new("python").arg("--version").output() {
        if py_out_status.status.success() {
            let py_out = dir.path().join("py_out");
            std::fs::create_dir_all(&py_out).unwrap();
            let status = Command::new("python")
                .arg("-c")
                .arg("import sys, zipfile; zipfile.ZipFile(sys.argv[1]).extractall(sys.argv[2])")
                .arg(&zip_path)
                .arg(&py_out)
                .status()
                .unwrap();
            assert!(
                status.success(),
                "Python zipfile failed to extract Fold ZIP"
            );
            let py_hashes = collect_tree_hashes(&py_out);
            assert_eq!(
                fold_hashes, py_hashes,
                "Fold vs Python zipfile hash mismatch!"
            );
            compared_external += 1;
        }
    }

    assert!(
        compared_external > 0,
        "No external archive extractor (libarchive/bsdtar, 7z, python) was available for differential verification"
    );
}

#[test]
fn differential_tar_gz_roundtrip_fold_vs_tar() {
    let dir = tempfile::tempdir().unwrap();
    let src_dir = dir.path().join("src");
    std::fs::create_dir_all(src_dir.join("sub")).unwrap();
    std::fs::write(src_dir.join("alpha.txt"), b"Alpha tar.gz content").unwrap();
    std::fs::write(src_dir.join("sub").join("beta.bin"), vec![42u8; 4096]).unwrap();

    let tgz_path = dir.path().join("bundle.tar.gz");
    {
        let mut storage = FileStorage::create(&tgz_path).unwrap();
        let mut sources = FileSourceManager::new(src_dir);
        let mut journal =
            FileJournal::open_or_create(&dir.path().join("tgz.fold-journal")).unwrap();
        compress_tar_gz(
            &mut storage,
            &mut sources,
            &mut journal,
            OperationMode::Safe,
            DeletePolicy::PermanentDelete,
            6,
        )
        .unwrap();
    }

    // Extract with Fold
    let fold_out = dir.path().join("fold_tgz_out");
    std::fs::create_dir_all(&fold_out).unwrap();
    {
        let mut storage = FileStorage::open(&tgz_path).unwrap();
        let mut output = DirOutput::new(fold_out.clone());
        extract_tar_gz(
            &mut storage,
            &mut output,
            OperationMode::Safe,
            &SafetyPolicy::default(),
        )
        .unwrap();
    }
    let fold_hashes = collect_tree_hashes(&fold_out);
    assert_eq!(fold_hashes.len(), 2);

    // Extract with OS `tar` (libarchive on Windows, GNU tar / libarchive on Linux)
    let tar_out = dir.path().join("tar_tgz_out");
    std::fs::create_dir_all(&tar_out).unwrap();
    let status = Command::new("tar")
        .arg("-xzf")
        .arg(&tgz_path)
        .arg("-C")
        .arg(&tar_out)
        .status()
        .unwrap();
    assert!(status.success(), "tar -xzf failed on Fold .tar.gz archive");
    let tar_hashes = collect_tree_hashes(&tar_out);
    assert_eq!(
        fold_hashes, tar_hashes,
        "Fold vs tar .tar.gz hash mismatch!"
    );
}
