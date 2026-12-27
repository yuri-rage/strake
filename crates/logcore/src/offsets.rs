//! Row offsets into a log file, for tables decoded from the file as they are read.

/// Where a table's rows are in its file, 4 bytes each: offsets in file order ascend, so
/// past 4 GiB only where each 4 GiB block starts is kept besides. (Out of order and past
/// 4 GiB, which only a table sorted by time can be, they are 8 bytes each.)
#[derive(Debug, Clone, PartialEq)]
pub enum Offsets {
    Packed {
        /// Each offset's low 32 bits.
        lo: Vec<u32>,
        /// For each 4 GiB block past the first, the first row in it or past it: row `i` is
        /// in block `starts.partition_point(|&s| s <= i)`.
        starts: Vec<usize>,
    },
    Wide(Vec<u64>),
}

impl Default for Offsets {
    fn default() -> Self {
        Offsets::Packed { lo: Vec::new(), starts: Vec::new() }
    }
}

impl Offsets {
    /// `rows` offsets.
    pub fn build(offs: impl Iterator<Item = usize> + Clone, rows: usize) -> Offsets {
        let mut lo = Vec::with_capacity(rows);
        let mut starts = Vec::new();
        for (i, o) in offs.clone().enumerate() {
            let block = ((o as u64) >> 32) as usize;
            if block < starts.len() {
                return Offsets::Wide(offs.map(|o| o as u64).collect());
            }
            while starts.len() < block {
                starts.push(i);
            }
            lo.push(o as u32);
        }
        Offsets::Packed { lo, starts }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn len(&self) -> usize {
        match self {
            Offsets::Packed { lo, .. } => lo.len(),
            Offsets::Wide(v) => v.len(),
        }
    }

    #[inline]
    pub fn get(&self, i: usize) -> usize {
        match self {
            Offsets::Packed { lo, starts } if starts.is_empty() => lo[i] as usize,
            Offsets::Packed { lo, starts } => {
                (lo[i] as u64 | (starts.partition_point(|&s| s <= i) as u64) << 32) as usize
            }
            Offsets::Wide(v) => v[i] as usize,
        }
    }

    pub fn take(&self, idx: &[usize]) -> Offsets {
        Offsets::build(idx.iter().map(|&i| self.get(i)), idx.len())
    }

    /// Room for `n` more offsets.
    pub fn reserve(&mut self, n: usize) {
        match self {
            Offsets::Packed { lo, .. } => lo.reserve_exact(n),
            Offsets::Wide(v) => v.reserve_exact(n),
        }
    }

    /// Add an offset no smaller than any before it (records in file order).
    pub fn push_ascending(&mut self, o: usize) {
        match self {
            Offsets::Packed { lo, starts } => {
                let block = ((o as u64) >> 32) as usize;
                debug_assert!(block >= starts.len(), "offset {o} is before the last block");
                while starts.len() < block {
                    starts.push(lo.len());
                }
                lo.push(o as u32);
            }
            Offsets::Wide(v) => v.push(o as u64),
        }
    }

    /// Every offset, in order, without a search per row.
    pub fn iter(&self) -> impl Iterator<Item = usize> + '_ {
        let (lo, starts, wide): (&[u32], &[usize], &[u64]) = match self {
            Offsets::Packed { lo, starts } => (lo, starts, &[]),
            Offsets::Wide(v) => (&[], &[], v),
        };
        let mut block = 0;
        let packed = lo.iter().enumerate().map(move |(i, &l)| {
            while block < starts.len() && starts[block] <= i {
                block += 1;
            }
            (l as u64 | (block as u64) << 32) as usize
        });
        packed.chain(wide.iter().map(|&o| o as usize))
    }
}
