use super::*;
unsafe extern "C" {
    fn type_icon(name: *const u16, folder: bool, dst: *mut u8) -> bool;
    #[link_name = "cache_budget"]
    fn native_cache_budget() -> u64;
    #[link_name = "free_memory"]
    fn native_free_memory() -> u64;
}
pub fn icon(path: &Path, dir: bool) -> Option<Pic> {
    // Serialize Shell calls and keep association icons out of the hot path.
    static ICONS: Mutex<Vec<(String, Pic)>> = Mutex::new(Vec::new());
    let mut icons = ICONS.lock().unwrap();
    let key = if dir {
        "folder".to_owned()
    } else {
        format!("file.{}", ext(path))
    };
    if let Some((_, pic)) = icons.iter().find(|(k, _)| *k == key) {
        return Some(pic.clone());
    }
    let mut pic = RgbaImage::new(64, 64);
    let suffix: Vec<u16> = key.encode_utf16().chain([0]).collect();
    if !unsafe { type_icon(suffix.as_ptr(), dir, pic.as_mut_ptr()) } {
        return None;
    }
    let pic = Arc::new(pic);
    if icons.len() >= 64 {
        icons.remove(0);
    }
    icons.push((key, pic.clone()));
    Some(pic)
}
pub fn cache_budget() -> u64 {
    unsafe { native_cache_budget() }
}
pub fn free_memory() -> u64 {
    unsafe { native_free_memory() }
}

pub fn roots() -> std::io::Result<Vec<PathBuf>> {
    unsafe extern "system" {
        fn GetLogicalDrives() -> u32;
    }
    let mask = unsafe { GetLogicalDrives() };
    if mask == 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(('A'..='Z')
        .enumerate()
        .filter(|(i, _)| mask & (1 << i) != 0)
        .map(|(_, c)| PathBuf::from(format!(r"{c}:\")))
        .filter(|p| fs::read_dir(p).is_ok())
        .collect())
}
