use parking_lot::{Condvar, Mutex};

/// How much of a mod is worked on at a time, in bytes of its files as the game reads them (SWMMPlus#37).
const AT_ONCE: u64 = 256 << 20;
/// The same on a PC with memory to spare: 256 MB is one or two textures of an HD pack, and left most of the processor
/// with nothing to do (SWMMPlus#39).
const AT_MOST: u64 = 1 << 30;
/// A texture needs about three times its size while it is packed, or merged into the game's folder.
const TIMES: u64 = 3;
/// What stays free for the rest of the PC.
const KEEP_FREE: u64 = 2 << 30;

/// Whether files of `size` bytes in all can be worked on at once with `free` bytes of memory.
pub fn fits(size: u64, free: impl FnOnce() -> u64) -> bool {
    size <= AT_ONCE || (size <= AT_MOST && free() >= KEEP_FREE + TIMES * size)
}

/// The memory other programs leave, and Windows can still promise (its page file can be full before the memory is).
#[cfg(windows)]
pub fn free_memory() -> u64 {
    #[repr(C)]
    struct MemoryStatus {
        length: u32,
        load: u32,
        // total and free: memory, memory and page file, this program's addresses
        sizes: [u64; 6],
        extended: u64,
    }
    #[link(name = "kernel32")]
    extern "system" {
        fn GlobalMemoryStatusEx(status: *mut MemoryStatus) -> i32;
    }
    let mut status = MemoryStatus { length: size_of::<MemoryStatus>() as u32, load: 0, sizes: [0; 6], extended: 0 };
    match unsafe { GlobalMemoryStatusEx(&mut status) } {
        0 => 0,
        _ => status.sizes[1].min(status.sizes[3]),
    }
}

#[cfg(not(windows))]
pub fn free_memory() -> u64 {
    let info = std::fs::read_to_string("/proc/meminfo").unwrap_or_default();
    let line = info.lines().find_map(|l| l.strip_prefix("MemAvailable:"));
    line.and_then(|l| l.trim().trim_end_matches("kB").trim().parse::<u64>().ok()).unwrap_or(0) << 10
}

/// Lets files in while they fit; a bigger one goes in alone. Only the thread that hands the files out waits here, never
/// one that works on them.
#[derive(Default)]
pub struct Room {
    used: Mutex<u64>,
    freed: Condvar,
}

pub struct Held<'a>(&'a Room, u64);

impl Room {
    pub fn take(&self, size: u64) -> Held<'_> {
        let mut used = self.used.lock();
        while *used > 0 && !fits(*used + size, free_memory) {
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
