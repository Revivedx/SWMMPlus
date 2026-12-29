use parking_lot::{Condvar, Mutex};

/// How much of a mod is worked on at a time, in bytes of its files as the game reads them (SWMMPlus#37). A texture needs
/// about three times its size while it is packed, or merged into the game's folder.
const AT_ONCE: u64 = 256 << 20;

/// Lets files in until they add up to AT_ONCE; a bigger one goes in alone. Only the thread that hands the files out
/// waits here, never one that works on them.
#[derive(Default)]
pub struct Room {
    used: Mutex<u64>,
    freed: Condvar,
}

pub struct Held<'a>(&'a Room, u64);

impl Room {
    pub fn take(&self, size: u64) -> Held<'_> {
        let mut used = self.used.lock();
        while *used > 0 && *used + size > AT_ONCE {
            self.freed.wait(&mut used);
        }
        *used += size;
        Held(self, size)
    }
}

impl Held<'_> {
    /// The file is done and only this much of it is still in memory: the rest is room for others.
    pub fn shrink(&mut self, size: u64) {
        let less = self.1.saturating_sub(size);
        *self.0.used.lock() -= less;
        self.1 -= less;
        self.0.freed.notify_all();
    }
}

impl Drop for Held<'_> {
    fn drop(&mut self) {
        *self.0.used.lock() -= self.1;
        self.0.freed.notify_all();
    }
}

/// The size of a file once decompressed: what its Yaz0 header says, or its size on disk.
pub fn unpacked_size(path: &std::path::Path) -> u64 {
    let mut head = [0u8; 8];
    let Ok(mut file) = std::fs::File::open(path) else { return 0 };
    let on_disk = file.metadata().map(|m| m.len()).unwrap_or(0);
    match std::io::Read::read_exact(&mut file, &mut head) {
        Ok(()) if head.starts_with(b"Yaz0") => {
            on_disk.max(u32::from_be_bytes([head[4], head[5], head[6], head[7]]) as u64)
        }
        _ => on_disk,
    }
}
