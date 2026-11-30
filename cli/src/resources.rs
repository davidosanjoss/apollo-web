pub const MIB: u64 = 1024 * 1024;

pub struct Limits {
    pub cache: u64,
    pub memory: u64,
    pub memory_cache: u64,
}

impl Limits {
    pub fn from_env() -> Result<Self, String> {
        Ok(Self {
            cache: read_mib("APOLLO_CACHE_MIB", 0, 256)?,
            memory: read_mib("APOLLO_RAM_MIB", 128, 4096)?,
            memory_cache: read_mib("APOLLO_MEMORY_CACHE_MIB", 0, 64)?,
        })
    }
}

fn read_mib(name: &str, default: u64, maximum: u64) -> Result<u64, String> {
    match std::env::var(name) {
        Ok(value) => value
            .parse::<u64>()
            .ok()
            .filter(|&mib| mib <= maximum)
            .map(|mib| mib * MIB)
            .ok_or_else(|| format!("{name} deve ser um inteiro entre 0 e {maximum} MiB.")),
        Err(std::env::VarError::NotPresent) => Ok(default * MIB),
        Err(error) => Err(format!("{name}: {error}")),
    }
}

pub fn pss() -> Option<u64> {
    let info = std::fs::read_to_string("/proc/self/smaps_rollup").ok()?;
    let value = info
        .lines()
        .find_map(|line| line.strip_prefix("Pss:"))?
        .split_whitespace()
        .next()?
        .parse::<u64>()
        .ok()?;
    value.checked_mul(1024)
}

pub fn cgroup_limit() -> Option<u64> {
    let groups = std::fs::read_to_string("/proc/self/cgroup").ok()?;
    let relative = groups.lines().find_map(|line| line.strip_prefix("0::/"))?;
    let root = std::path::Path::new("/sys/fs/cgroup");
    // The effective ceiling may belong to an ancestor of the browser's scope.
    let group = root.join(relative);
    let mut limit = None::<u64>;
    for directory in group
        .ancestors()
        .take_while(|directory| directory.starts_with(root))
    {
        if let Ok(value) = std::fs::read_to_string(directory.join("memory.max"))
            && let Ok(value) = value.trim().parse::<u64>()
        {
            limit = Some(limit.map_or(value, |limit| limit.min(value)));
        }
    }
    limit
}

pub fn evictions(
    total: u64,
    budget: u64,
    oldest_first: impl IntoIterator<Item = (usize, u64)>,
) -> Vec<usize> {
    let mut total = total;
    let mut result = Vec::new();
    for (id, bytes) in oldest_first {
        if total <= budget {
            break;
        }
        total = total.saturating_sub(bytes);
        result.push(id);
    }
    result
}
