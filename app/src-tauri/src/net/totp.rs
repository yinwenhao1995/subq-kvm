//! TOTP（RFC 6238）：文件服务器登录的二次验证。

use hmac::{Hmac, KeyInit, Mac};
use sha1::Sha1;

/// 6 位 TOTP（30 秒步长）。
pub fn totp(secret: &[u8], unix_secs: u64) -> u32 {
    hotp(secret, unix_secs / 30)
}

/// HOTP（RFC 4226）。
pub fn hotp(secret: &[u8], counter: u64) -> u32 {
    let mut mac = Hmac::<Sha1>::new_from_slice(secret).expect("HMAC 支持任意长度密钥");
    mac.update(&counter.to_be_bytes());
    let digest = mac.finalize().into_bytes();
    let offset = usize::from(digest[19] & 0x0f);
    let binary = (u32::from(digest[offset] & 0x7f) << 24)
        | (u32::from(digest[offset + 1]) << 16)
        | (u32::from(digest[offset + 2]) << 8)
        | u32::from(digest[offset + 3]);
    binary % 1_000_000
}

/// base32 解码（RFC 4648，忽略空格、'-' 与 '='，大小写不敏感）。
pub fn base32_decode(input: &str) -> Option<Vec<u8>> {
    const ALPHABET: &[u8; 32] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";
    let mut buffer: u32 = 0;
    let mut bits = 0u32;
    let mut out = Vec::new();
    for byte in input.bytes() {
        if matches!(byte, b'=' | b' ' | b'-') {
            continue;
        }
        let value = ALPHABET
            .iter()
            .position(|item| item.eq_ignore_ascii_case(&byte))? as u32;
        buffer = (buffer << 5) | value;
        bits += 5;
        if bits >= 8 {
            bits -= 8;
            out.push((buffer >> bits) as u8);
        }
    }
    Some(out)
}

/// 校验 6 位验证码，允许前后各一个时间步的时钟误差。
pub fn valid_code(secret: &[u8], code: u32, unix_secs: u64) -> bool {
    [unix_secs.saturating_sub(30), unix_secs, unix_secs + 30]
        .iter()
        .any(|time| totp(secret, *time) == code)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RFC 4226 附录 D 的测试密钥与序列。
    const SECRET: &[u8] = b"12345678901234567890";

    #[test]
    fn hotp_matches_rfc4226_vectors() {
        let expected = [
            755224, 287082, 359152, 969429, 338314, 254676, 287922, 162583, 399871, 520489,
        ];
        for (counter, code) in expected.iter().enumerate() {
            assert_eq!(hotp(SECRET, counter as u64), *code, "counter={counter}");
        }
    }

    #[test]
    fn totp_matches_rfc6238_time_step() {
        // RFC 6238: T=59（SHA1，8 位时 94287082）→ 30 秒步长下是 counter=1。
        assert_eq!(totp(SECRET, 59), 287082);
        assert_eq!(totp(SECRET, 60), 359152);
        assert_eq!(totp(SECRET, 29), 755224);
    }

    #[test]
    fn base32_decodes_rfc4648_examples() {
        assert_eq!(base32_decode("JBSWY3DPEHPK3PXP"), Some(b"Hello!".iter().copied().chain([0xDE, 0xAD, 0xBE, 0xEF]).collect()));
        assert_eq!(base32_decode("MY======"), Some(b"f".to_vec()));
        assert_eq!(base32_decode("MZXQ===="), Some(b"fo".to_vec()));
        assert_eq!(base32_decode("MZXW6==="), Some(b"foo".to_vec()));
        assert_eq!(base32_decode("MZXW6YQ="), Some(b"foob".to_vec()));
        assert_eq!(base32_decode("MZXW6YTB"), Some(b"fooba".to_vec()));
        assert_eq!(base32_decode("MZXW6YTBOI======"), Some(b"foobar".to_vec()));
        assert_eq!(base32_decode("jbswy3dp"), Some(b"Hello".to_vec()), "大小写不敏感");
        assert_eq!(base32_decode("JBSW1"), None, "非法字符");
    }

    #[test]
    fn validates_codes_with_clock_skew() {
        let now = 1_000_000u64;
        let code = totp(SECRET, now);
        assert!(valid_code(SECRET, code, now));
        assert!(valid_code(SECRET, totp(SECRET, now - 30), now), "允许前一步");
        assert!(valid_code(SECRET, totp(SECRET, now + 30), now), "允许后一步");
        assert!(!valid_code(SECRET, totp(SECRET, now + 120), now));
        assert!(!valid_code(SECRET, (code + 1) % 1_000_000, now));
    }
}