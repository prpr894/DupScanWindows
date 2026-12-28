/// Keep the compare stage busy long enough to capture a pause after a confirmed pair.
pub fn edited_pair() -> (String, String) {
    // Stay within the exact edit-distance track (<= 32768 chars) using non-periodic
    // CJK chars and 3% dispersed edits so LSH recalls it while rapidfuzz leaves a
    // reliable debug-mode pause window.
    const ALPHA: &[char] = &[
        '青', '云', '山', '夜', '色', '如', '墨', '风', '声', '鹤', '唳', '少', '年', '执', '剑',
        '静', '立', '石', '阶', '之', '上', '心', '念', '电', '转', '明',
    ];
    let mut a = String::with_capacity(32000 * 3);
    let mut b = String::with_capacity(32000 * 3);
    let mut rng = 0x1234_5678_9abc_def1_u64;
    for i in 0..32000usize {
        rng = rng
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        let idx = ((rng >> 33) as usize) % ALPHA.len();
        a.push(ALPHA[idx]);
        if i == 0 || i == 31999 || i % 33 == 16 {
            b.push(ALPHA[(idx + 1) % ALPHA.len()]);
        } else {
            b.push(ALPHA[idx]);
        }
    }
    (a, b)
}
