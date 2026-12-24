//! Facts about the device. The Android and iOS download code joins this crate later.

/// Physical memory in bytes as the system reports it, or 0 if unknown.
pub fn total_memory() -> u64 {
    imp::total_memory().unwrap_or(0)
}

/// Threads to generate with: the fast cores, at most 4. Slow cores hold the
/// others back, because every step waits for the last thread.
pub fn generation_threads() -> u32 {
    imp::fast_cores()
        .or_else(|| std::thread::available_parallelism().ok().map(|n| n.get() as u32))
        .unwrap_or(1)
        .clamp(1, 4)
}

pub fn has_gpu() -> bool {
    // Android gets this once the OpenCL path exists.
    cfg!(target_os = "ios")
}

#[cfg(any(target_os = "linux", target_os = "android"))]
mod imp {
    use std::fs;

    pub fn total_memory() -> Option<u64> {
        parse_meminfo(&fs::read_to_string("/proc/meminfo").ok()?)
    }

    pub fn parse_meminfo(text: &str) -> Option<u64> {
        let kb = text.lines().find_map(|l| l.strip_prefix("MemTotal:"))?;
        Some(kb.trim().strip_suffix("kB")?.trim().parse::<u64>().ok()? * 1024)
    }

    pub fn fast_cores() -> Option<u32> {
        let speeds = (0..64)
            .map_while(|n| {
                let path = format!("/sys/devices/system/cpu/cpu{n}/cpufreq/cpuinfo_max_freq");
                fs::read_to_string(path).ok()?.trim().parse().ok()
            })
            .collect::<Vec<u64>>();
        count_fast(&speeds)
    }

    /// Cores faster than the slowest kind, or all of them if they are the same.
    pub fn count_fast(speeds: &[u64]) -> Option<u32> {
        let slowest = speeds.iter().min()?;
        let fast = speeds.iter().filter(|s| *s > slowest).count();
        Some(if fast == 0 { speeds.len() } else { fast } as u32)
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn reads_total_memory() {
            assert_eq!(parse_meminfo("MemTotal:        7812345 kB\nMemFree: 1 kB\n"), Some(7_812_345 * 1024));
            assert_eq!(parse_meminfo("nonsense"), None);
        }

        #[test]
        fn counts_big_and_middle_cores() {
            // Pixel 9a: four small, three middle, one big.
            let g4 = [1_950, 1_950, 1_950, 1_950, 2_600, 2_600, 2_600, 3_100];
            assert_eq!(count_fast(&g4), Some(4));
            assert_eq!(count_fast(&[2_000; 4]), Some(4));
            assert_eq!(count_fast(&[]), None);
        }
    }
}

#[cfg(target_vendor = "apple")]
mod imp {
    use std::ffi::CStr;

    pub fn total_memory() -> Option<u64> {
        sysctl::<u64>(c"hw.memsize")
    }

    pub fn fast_cores() -> Option<u32> {
        sysctl::<u32>(c"hw.perflevel0.physicalcpu")
    }

    fn sysctl<T: Default>(name: &CStr) -> Option<T> {
        let mut value = T::default();
        let mut len = size_of::<T>();
        // SAFETY: `value` is a plain integer with room for `len` bytes, and the name is a C string.
        let rc = unsafe {
            libc::sysctlbyname(name.as_ptr(), (&raw mut value).cast(), &mut len, std::ptr::null_mut(), 0)
        };
        (rc == 0 && len == size_of::<T>()).then_some(value)
    }
}

#[cfg(not(any(target_os = "linux", target_os = "android", target_vendor = "apple")))]
mod imp {
    pub fn total_memory() -> Option<u64> {
        None
    }

    pub fn fast_cores() -> Option<u32> {
        None
    }
}
