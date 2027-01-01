//! Edit distance.
//! Ported from `common/src/util/levenshtein.ts`.

pub fn levenshtein(a: &str, b: &str) -> usize {
    if a == b {
        return 0;
    }
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    for (i, a_char) in a.iter().enumerate() {
        let mut corner = prev[0];
        prev[0] = i + 1;
        for (j, b_char) in b.iter().enumerate() {
            let tmp = prev[j + 1];
            let cost = usize::from(a_char != b_char);
            prev[j + 1] = (prev[j + 1] + 1)
                .min(prev[j] + 1)
                .min(corner + cost);
            corner = tmp;
        }
    }
    prev[b.len()]
}
