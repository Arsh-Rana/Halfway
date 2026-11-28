use crate::error::EngineError;

const GF_POLY: u16 = 0x11D;

#[derive(Debug, Clone)]
struct Gf256 {
    exp: [u8; 512],
    log: [u8; 256],
}

impl Gf256 {
    fn new() -> Self {
        let mut exp = [0u8; 512];
        let mut log = [0u8; 256];
        let mut x: u16 = 1;
        for i in 0..255 {
            exp[i] = x as u8;
            exp[i + 255] = x as u8;
            log[x as usize] = i as u8;
            x <<= 1;
            if (x & 0x100) != 0 {
                x ^= GF_POLY;
            }
        }
        Self { exp, log }
    }

    #[inline]
    fn mul(&self, a: u8, b: u8) -> u8 {
        if a == 0 || b == 0 {
            0
        } else {
            self.exp[(self.log[a as usize] as usize) + (self.log[b as usize] as usize)]
        }
    }

    #[inline]
    fn inv(&self, a: u8) -> u8 {
        assert!(a != 0, "Cannot invert zero in GF(2^8)");
        self.exp[255 - (self.log[a as usize] as usize)]
    }
}

/// Pure-Rust Cauchy Reed-Solomon erasure coder over GF(2^8).
/// Protects `data_shards` with `parity_shards` so any up to `parity_shards` lost or
/// corrupted shards can be reconstructed exactly.
#[derive(Debug, Clone)]
pub struct ReedSolomon {
    gf: Gf256,
    pub data_shards: usize,
    pub parity_shards: usize,
    /// `parity_shards x data_shards` Cauchy encoding matrix.
    cauchy: Vec<Vec<u8>>,
}

impl ReedSolomon {
    pub fn new(data_shards: usize, parity_shards: usize) -> Result<Self, EngineError> {
        if data_shards == 0 || parity_shards == 0 || data_shards + parity_shards > 255 {
            return Err(EngineError::InvalidArchive(format!(
                "Invalid Reed-Solomon shard counts: data={}, parity={}",
                data_shards, parity_shards
            )));
        }
        let gf = Gf256::new();
        let mut cauchy = vec![vec![0u8; data_shards]; parity_shards];
        for (r, row) in cauchy.iter_mut().enumerate() {
            let x_r = (data_shards + r) as u8;
            for (c, cell) in row.iter_mut().enumerate() {
                let y_c = c as u8;
                *cell = gf.inv(x_r ^ y_c);
            }
        }
        Ok(Self {
            gf,
            data_shards,
            parity_shards,
            cauchy,
        })
    }

    /// Generates `parity_shards` equal-length parity buffers for `data` shards.
    pub fn encode_parity(&self, data: &[Vec<u8>]) -> Result<Vec<Vec<u8>>, EngineError> {
        if data.len() != self.data_shards {
            return Err(EngineError::InvalidArchive(
                "Data shard count mismatch".into(),
            ));
        }
        let shard_len = data[0].len();
        if data.iter().any(|s| s.len() != shard_len) {
            return Err(EngineError::InvalidArchive(
                "All shards must have equal length".into(),
            ));
        }

        let mut parity = vec![vec![0u8; shard_len]; self.parity_shards];
        for (r, p_shard) in parity.iter_mut().enumerate() {
            for (c, d_shard) in data.iter().enumerate() {
                let coeff = self.cauchy[r][c];
                if coeff == 0 {
                    continue;
                }
                for (dst, &src) in p_shard.iter_mut().zip(d_shard.iter()) {
                    *dst ^= self.gf.mul(coeff, src);
                }
            }
        }
        Ok(parity)
    }

    /// Reconstructs all `data_shards` given `shards` of length `data_shards + parity_shards`
    /// where missing/corrupted shards are `None`. Succeeds as long as at least `data_shards` are `Some`.
    pub fn reconstruct_data(
        &self,
        shards: &[Option<Vec<u8>>],
    ) -> Result<Vec<Vec<u8>>, EngineError> {
        let total = self.data_shards + self.parity_shards;
        if shards.len() != total {
            return Err(EngineError::InvalidArchive(
                "Shard slice length mismatch".into(),
            ));
        }

        let mut present: Vec<(usize, &Vec<u8>)> = Vec::with_capacity(self.data_shards);
        for (idx, s) in shards.iter().enumerate() {
            if let Some(buf) = s {
                present.push((idx, buf));
                if present.len() == self.data_shards {
                    break;
                }
            }
        }

        if present.len() < self.data_shards {
            return Err(EngineError::InvalidArchive(format!(
                "Not enough surviving shards for Reed-Solomon recovery: have {}, need {}",
                present.len(),
                self.data_shards
            )));
        }

        let shard_len = present[0].1.len();
        if present.iter().any(|(_, b)| b.len() != shard_len) {
            return Err(EngineError::InvalidArchive(
                "Corrupt shard length during RS recovery".into(),
            ));
        }

        // Build K x K submatrix from (I_K ; Cauchy) and invert via Gauss-Jordan
        let k = self.data_shards;
        let mut mat = vec![vec![0u8; k]; k];
        let mut inv = vec![vec![0u8; k]; k];
        for i in 0..k {
            inv[i][i] = 1;
            let row_idx = present[i].0;
            if row_idx < k {
                mat[i][row_idx] = 1;
            } else {
                mat[i].copy_from_slice(&self.cauchy[row_idx - k]);
            }
        }

        for col in 0..k {
            // Find non-zero pivot
            let pivot_row = (col..k)
                .find(|&r| mat[r][col] != 0)
                .ok_or_else(|| EngineError::InvalidArchive("Singular RS recovery matrix".into()))?;
            if pivot_row != col {
                mat.swap(col, pivot_row);
                inv.swap(col, pivot_row);
            }
            let scale = self.gf.inv(mat[col][col]);
            for j in 0..k {
                mat[col][j] = self.gf.mul(mat[col][j], scale);
                inv[col][j] = self.gf.mul(inv[col][j], scale);
            }
            for r in 0..k {
                if r == col || mat[r][col] == 0 {
                    continue;
                }
                let factor = mat[r][col];
                for j in 0..k {
                    mat[r][j] ^= self.gf.mul(factor, mat[col][j]);
                    inv[r][j] ^= self.gf.mul(factor, inv[col][j]);
                }
            }
        }

        // Multiply inv * present_shards -> recovered original data shards
        let mut recovered = vec![vec![0u8; shard_len]; k];
        for r in 0..k {
            for c in 0..k {
                let coeff = inv[r][c];
                if coeff == 0 {
                    continue;
                }
                let src_shard = present[c].1;
                for (dst, &src) in recovered[r].iter_mut().zip(src_shard.iter()) {
                    *dst ^= self.gf.mul(coeff, src);
                }
            }
        }

        Ok(recovered)
    }
}

/// Splits a byte slice into `data_shards` padded equal-size shards, returning `(shards, original_len)`.
pub fn split_into_shards(data: &[u8], data_shards: usize) -> (Vec<Vec<u8>>, usize) {
    let orig_len = data.len();
    let shard_len = orig_len.div_ceil(data_shards).max(1);
    let mut shards = Vec::with_capacity(data_shards);
    for i in 0..data_shards {
        let start = i * shard_len;
        let end = ((i + 1) * shard_len).min(orig_len);
        let mut s = vec![0u8; shard_len];
        if start < orig_len {
            s[..end - start].copy_from_slice(&data[start..end]);
        }
        shards.push(s);
    }
    (shards, orig_len)
}

pub fn join_shards(shards: &[Vec<u8>], original_len: usize) -> Vec<u8> {
    let mut out = Vec::with_capacity(original_len);
    for s in shards {
        out.extend_from_slice(s);
    }
    out.truncate(original_len);
    out
}
