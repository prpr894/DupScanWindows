//! Exact character edit distance. Short comparisons use rapidfuzz. The larger
//! case uses a block bit-vector with Ukkonen banded pruning so the UI can
//! pause/cancel inside one comparison.
use crate::Control;
use rapidfuzz::distance::levenshtein;
use std::{borrow::Cow, collections::HashMap, sync::Arc};

/// Cached character representation so repeated comparisons against the same anchor
/// or query do not re-allocate and decode UTF-8 on every candidate.
pub(crate) enum PreparedText {
    Ascii(Arc<[u8]>),
    Chars(Arc<[char]>),
}
impl PreparedText {
    pub(crate) fn from_str(s: &str) -> Self {
        if s.is_ascii() {
            Self::Ascii(Arc::from(s.as_bytes()))
        } else {
            Self::Chars(Arc::from(s.chars().collect::<Vec<_>>()))
        }
    }
    pub(crate) fn byte_size(&self) -> usize {
        match self {
            Self::Ascii(b) => b.len(),
            Self::Chars(c) => c.len() * std::mem::size_of::<char>(),
        }
    }
    fn as_chars(&self) -> Cow<'_, [char]> {
        match self {
            Self::Chars(c) => Cow::Borrowed(c),
            Self::Ascii(b) => Cow::Owned(b.iter().map(|&x| x as char).collect()),
        }
    }
}

#[cfg(test)]
pub(crate) fn score(
    a: &str,
    b: &str,
    longer: u32,
    threshold: u8,
    ctl: &Control,
) -> Result<f64, String> {
    let budget = longer as usize * (100 - threshold as usize) / 100;
    let left = PreparedText::from_str(a);
    let right = PreparedText::from_str(b);
    Ok(score_prepared(&left, &right, longer, budget, ctl)?.unwrap_or(0.))
}

pub(crate) fn score_prepared(
    a: &PreparedText,
    b: &PreparedText,
    longer: u32,
    max_dist: usize,
    ctl: &Control,
) -> Result<Option<f64>, String> {
    ctl.check()?;
    if let (PreparedText::Ascii(left), PreparedText::Ascii(right)) = (a, b) {
        let (short, long) = if left.len() <= right.len() {
            (&left[..], &right[..])
        } else {
            (&right[..], &left[..])
        };
        let start = short.iter().zip(long).take_while(|(x, y)| x == y).count();
        let end = short[start..]
            .iter()
            .rev()
            .zip(long[start..].iter().rev())
            .take_while(|(x, y)| x == y)
            .count();
        let pattern = &short[start..short.len() - end];
        let text = &long[start..long.len() - end];
        if pattern.len().abs_diff(text.len()) > max_dist {
            return Ok(None);
        }
        if pattern.is_empty() {
            return Ok((text.len() <= max_dist).then(|| pct_value(text.len(), longer)));
        }
        if pattern.len().max(text.len()) <= 32768 {
            let args = levenshtein::Args::default().score_cutoff(max_dist);
            let dist = levenshtein::distance_with_args(
                pattern.iter().copied(),
                text.iter().copied(),
                &args,
            );
            return Ok(dist.map(|d| pct_value(d, longer)));
        }
    }
    let left = a.as_chars();
    let right = b.as_chars();
    let (short, long) = if left.len() <= right.len() {
        (&left[..], &right[..])
    } else {
        (&right[..], &left[..])
    };
    let start = short.iter().zip(long).take_while(|(x, y)| x == y).count();
    let end = short[start..]
        .iter()
        .rev()
        .zip(long[start..].iter().rev())
        .take_while(|(x, y)| x == y)
        .count();
    let pattern = &short[start..short.len() - end];
    let text = &long[start..long.len() - end];
    if pattern.len().abs_diff(text.len()) > max_dist {
        return Ok(None);
    }
    if pattern.is_empty() {
        return Ok((text.len() <= max_dist).then(|| pct_value(text.len(), longer)));
    }
    if pattern.len().max(text.len()) <= 32768 {
        let args = levenshtein::Args::default().score_cutoff(max_dist);
        let dist =
            levenshtein::distance_with_args(pattern.iter().copied(), text.iter().copied(), &args);
        return Ok(dist.map(|d| pct_value(d, longer)));
    }
    Ok(distance(pattern, text, max_dist, ctl)?.map(|d| pct_value(d, longer)))
}
fn pct_value(distance: usize, longer: u32) -> f64 {
    100. - 100. * distance as f64 / f64::from(longer.max(1))
}

#[inline]
fn step_block(
    eq: u64,
    pv: &mut u64,
    mv: &mut u64,
    carry: &mut bool,
    plus: &mut u64,
    minus: &mut u64,
) -> (u64, u64) {
    let vertical = eq | *mv;
    let (sum, c1) = (eq & *pv).overflowing_add(*pv);
    let (sum, c2) = sum.overflowing_add(u64::from(*carry));
    *carry = c1 || c2;
    let horizontal = (sum ^ *pv) | eq;
    let ph = *mv | !(horizontal | *pv);
    let mh = *pv & horizontal;
    let sh = (ph << 1) | *plus;
    let sl = (mh << 1) | *minus;
    *plus = ph >> 63;
    *minus = mh >> 63;
    *pv = sl | !(vertical | sh);
    *mv = sh & vertical;
    (ph, mh)
}

/// Myers' bit-vector recurrence with Ukkonen active-band pruning over a logical
/// integer of pattern.len() bits. Sparse per-character masks avoid an
/// alphabet-sized matrix for CJK text.
fn distance(
    pattern: &[char],
    text: &[char],
    budget: usize,
    ctl: &Control,
) -> Result<Option<usize>, String> {
    if pattern.len().abs_diff(text.len()) > budget {
        return Ok(None);
    }
    if pattern.is_empty() {
        return Ok(Some(text.len()));
    }
    let blocks = pattern.len().div_ceil(64);
    let last_bit = 1_u64 << ((pattern.len() - 1) % 64);
    let word_len = |k: usize| {
        if k == blocks - 1 {
            pattern.len() - k * 64
        } else {
            64
        }
    };
    let word_last_bit = |k: usize| {
        if k == blocks - 1 {
            last_bit
        } else {
            1_u64 << 63
        }
    };
    let mut masks = HashMap::<char, Vec<(usize, u64)>>::new();
    for (i, &ch) in pattern.iter().enumerate() {
        if i % 4096 == 0 {
            ctl.check()?;
        }
        let seq = masks.entry(ch).or_default();
        if seq.last().is_none_or(|(b, _)| *b != i / 64) {
            seq.push((i / 64, 0))
        }
        seq.last_mut().unwrap().1 |= 1u64 << (i % 64);
    }
    let mut positive = vec![u64::MAX; blocks];
    let mut negative = vec![0u64; blocks];
    let mut equal = vec![0u64; blocks];
    // Score at the bottom row of each 64-bit block (Myers 1999 Section 4.2).
    let mut block_score = vec![0_usize; blocks];
    for (k, s) in block_score.iter_mut().enumerate() {
        *s = ((k + 1) * 64).min(pattern.len());
    }
    let mut last_block = (budget / 64).min(blocks - 1);
    for (row, ch) in text.iter().enumerate() {
        if row % 16 == 0 {
            ctl.check()?;
        }
        let mask = masks.get(ch).map(Vec::as_slice).unwrap_or_default();
        let active_limit = (last_block + 1).min(blocks - 1);
        for &(i, bits) in mask {
            if i <= active_limit {
                equal[i] = bits;
            }
        }
        let prev_top_score = block_score[last_block];
        let (mut carry, mut plus, mut minus) = (false, 1u64, 0u64);
        for k in 0..=last_block {
            let (ph, mh) = step_block(
                equal[k],
                &mut positive[k],
                &mut negative[k],
                &mut carry,
                &mut plus,
                &mut minus,
            );
            let lb = word_last_bit(k);
            let inc = usize::from(ph & lb != 0);
            let dec = usize::from(mh & lb != 0);
            debug_assert!(
                block_score[k] + inc >= dec,
                "k={k} row={row} last_block={last_block} score={} inc={inc} dec={dec} blocks={blocks} pat_len={} text_len={} budget={budget}",
                block_score[k], pattern.len(), text.len()
            );
            block_score[k] = block_score[k] + inc - dec;
        }
        // Myers' Ukkonen expansion: at most one block can become newly active when
        // tracking the highest block whose cells may still be <= budget.
        // Whenever block_score[last_block] <= budget + 1, or when the previous column's
        // bottom score was <= budget, compute block last_block + 1 using the exact
        // carry and horizontal deltas exiting last_block.
        if last_block + 1 < blocks
            && (block_score[last_block] <= budget || prev_top_score <= budget)
        {
            let next_k = last_block + 1;
            let eq = equal[next_k];
            // Wait: if next_k was previously active before a shrink, block_score[next_k]
            // was invalidated; reset it relative to the previous column's bottom value.
            // Since shrink requires block_score >= budget + word_len, all cells in next_k
            // were strictly > budget while inactive.
            let mut next_score = prev_top_score + word_len(next_k);
            positive[next_k] = u64::MAX;
            negative[next_k] = 0;
            let (ph, mh) = step_block(
                eq,
                &mut positive[next_k],
                &mut negative[next_k],
                &mut carry,
                &mut plus,
                &mut minus,
            );
            let lb = word_last_bit(next_k);
            let inc = usize::from(ph & lb != 0);
            let dec = usize::from(mh & lb != 0);
            next_score = next_score + inc - dec;
            block_score[next_k] = next_score;
            last_block = next_k;
        }
        // Shrink inactive top blocks strictly when every cell in the block is > budget:
        // since vertical steps are in {-1, 0, +1}, bottom >= budget + word_len implies all cells > budget.
        // Do not shrink when next_k itself could still be entered diagonally from prev_top_score <= budget.
        while last_block > 0
            && block_score[last_block] >= budget + word_len(last_block)
            && block_score[last_block - 1] > budget
        {
            last_block -= 1;
        }
        for &(i, _) in mask {
            if i <= active_limit {
                equal[i] = 0;
            }
        }
        // Each remaining character can decrease the distance by at most one.
        if last_block == blocks - 1 && block_score[last_block] > budget + text.len() - row - 1 {
            return Ok(None);
        }
    }
    if last_block == blocks - 1 && block_score[last_block] <= budget {
        Ok(Some(block_score[last_block]))
    } else {
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn compare_with_reference_at_word_boundaries() {
        let mut seed = 7u32;
        let mut make = |n: usize| {
            (0..n)
                .map(|_| {
                    seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                    ['中', 'a', '文', '\n', '😊', 'b', 'X'][(seed >> 16) as usize % 7]
                })
                .collect::<Vec<_>>()
        };
        for x in [0, 1, 3, 31, 63, 64, 65, 66, 127, 128, 129, 192, 321] {
            for delta in [0, 1, 9, 64] {
                let a = make(x);
                let mut b = make(x + delta);
                for i in 0..x {
                    if i % 13 != 0 {
                        b[i] = a[i]
                    }
                }
                let expected = levenshtein::distance(a.iter().copied(), b.iter().copied());
                let c = Control::default();
                assert_eq!(distance(&a, &b, expected, &c).unwrap(), Some(expected));
                assert_eq!(distance(&b, &a, expected, &c).unwrap(), Some(expected));
                if expected > 0 {
                    assert_eq!(distance(&a, &b, expected - 1, &c).unwrap(), None);
                }
            }
        }
    }
    #[test]
    fn long_documents_preserve_denominator_and_cancel() {
        let left = "甲乙丙丁".repeat(10000);
        let right = left.replacen('乙', "未", 10);
        let c = Control::default();
        assert!((score(&left, &right, 40000, 99, &c).unwrap() - 99.975).abs() < 1e-8);
        c.cancel();
        assert!(score(&left, &right, 40000, 90, &c).is_err());
    }
}
