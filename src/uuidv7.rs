//! RFC 9562 version-7 UUID.
//! Ported from `common/src/util/uuidv7.ts`.

fn default_random(bytes: &mut [u8; 16]) {
    let len = bytes.len();
    if let Ok(data) = std::fs::read("/dev/urandom")
        && data.len() >= len
    {
        bytes.copy_from_slice(&data[..len]);
        return;
    }
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    let mut state = (now as u64) ^ 0x9e37_79b9_7f4a_7c15;
    for byte in bytes.iter_mut() {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        *byte = state as u8;
    }
}

pub fn uuidv7() -> String {
    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0);
    uuidv7_with(now_ms, &default_random)
}

pub fn uuidv7_with(now_ms: u64, random: &dyn Fn(&mut [u8; 16])) -> String {
    let mut bytes = [0u8; 16];
    random(&mut bytes);
    let ms = now_ms;
    bytes[0] = ((ms >> 40) & 0xff) as u8;
    bytes[1] = ((ms >> 32) & 0xff) as u8;
    bytes[2] = ((ms >> 24) & 0xff) as u8;
    bytes[3] = ((ms >> 16) & 0xff) as u8;
    bytes[4] = ((ms >> 8) & 0xff) as u8;
    bytes[5] = (ms & 0xff) as u8;
    bytes[6] = (bytes[6] & 0x0f) | 0x70;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    let hex: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
    format!(
        "{}-{}-{}-{}-{}",
        &hex[0..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..]
    )
}
