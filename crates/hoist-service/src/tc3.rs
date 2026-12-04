//! TC3-HMAC-SHA256, the signature of every call of Tencent Cloud's API:
//! a POST of JSON to `/`, signing `content-type`, `host` and
//! `x-tc-action`.

use sha2::{Digest, Sha256};

/// The content type every call is sent with, as it is signed.
pub const CONTENT_TYPE: &str = "application/json; charset=utf-8";

/// What one call signs: its credentials, its service and host, its action,
/// its body, and the second it is made at.
pub struct Signed<'a> {
    pub secret_id: &'a str,
    pub secret_key: &'a str,
    pub service: &'a str,
    pub host: &'a str,
    pub action: &'a str,
    pub payload: &'a str,
    pub timestamp: u64,
}

/// The `Authorization` header of the call.
pub fn authorization(call: &Signed) -> String {
    let date = date(call.timestamp);
    let canonical = format!(
        "POST\n/\n\ncontent-type:{CONTENT_TYPE}\nhost:{}\nx-tc-action:{}\n\ncontent-type;host;x-tc-action\n{}",
        call.host,
        call.action.to_ascii_lowercase(),
        hex(&Sha256::digest(call.payload.as_bytes()))
    );
    let scope = format!("{date}/{}/tc3_request", call.service);
    let to_sign = format!(
        "TC3-HMAC-SHA256\n{}\n{scope}\n{}",
        call.timestamp,
        hex(&Sha256::digest(canonical.as_bytes()))
    );
    let key = format!("TC3{}", call.secret_key);
    let key = hmac(key.as_bytes(), date.as_bytes());
    let key = hmac(&key, call.service.as_bytes());
    let key = hmac(&key, b"tc3_request");
    let signature = hex(&hmac(&key, to_sign.as_bytes()));
    format!(
        "TC3-HMAC-SHA256 Credential={}/{scope}, SignedHeaders=content-type;host;x-tc-action, Signature={signature}",
        call.secret_id
    )
}

/// HMAC-SHA256 of `message` under `key` (RFC 2104).
fn hmac(key: &[u8], message: &[u8]) -> Vec<u8> {
    const BLOCK: usize = 64;
    let mut block = [0u8; BLOCK];
    if key.len() > BLOCK {
        let digest = Sha256::digest(key);
        block[..digest.len()].copy_from_slice(&digest);
    } else {
        block[..key.len()].copy_from_slice(key);
    }
    let mut inner = Sha256::new();
    inner.update(block.map(|b| b ^ 0x36));
    inner.update(message);
    let mut outer = Sha256::new();
    outer.update(block.map(|b| b ^ 0x5c));
    outer.update(inner.finalize());
    outer.finalize().to_vec()
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// The UTC date of `timestamp`, `YYYY-MM-DD`: the civil date of its day
/// since 1970-01-01 (Howard Hinnant's `civil_from_days`).
fn date(timestamp: u64) -> String {
    let days = timestamp / 86_400 + 719_468;
    let era = days / 146_097;
    let day_of_era = days % 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_index = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_index + 2) / 5 + 1;
    let month = if month_index < 10 {
        month_index + 3
    } else {
        month_index - 9
    };
    let year = year_of_era + era * 400 + u64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02}")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Tencent Cloud's own worked example (its API's signature v3 page):
    /// CVM DescribeInstances, its payload and timestamp, with an id and key
    /// made up here (the id in no key's shape, which secret scanners flag;
    /// the signature hangs on the key alone); the expected value is what an independent implementation of
    /// that page (Python's hmac and hashlib) answers for the same inputs.
    #[test]
    fn it_signs_as_tencent_cloud_documents() {
        let call = Signed {
            secret_id: "example-secret-id",
            secret_key: "Gu5t9xGARNpq86cd98joQYCN3EXAMPLE",
            service: "cvm",
            host: "cvm.tencentcloudapi.com",
            action: "DescribeInstances",
            payload: r#"{"Limit": 1, "Filters": [{"Values": ["未命名"], "Name": "instance-name"}]}"#,
            timestamp: 1_551_113_065,
        };
        assert_eq!(
            authorization(&call),
            "TC3-HMAC-SHA256 Credential=example-secret-id/2019-02-25/cvm/tc3_request, SignedHeaders=content-type;host;x-tc-action, Signature=cad60d6debf468e221141dbfeb0acef785415fc93660e8a6c87fbd8768a5cd74"
        );
    }

    /// A key of a whole block is used as it is, a longer one by its digest
    /// (RFC 2104): the expected values are Python's hmac and hashlib.
    #[test]
    fn a_key_of_a_block_or_longer_signs_as_rfc_2104_says() {
        for (length, expected) in [
            (
                64,
                "890f3a16e0ca0aaa3bf180f70fa8e3970b3fd6505e98fde157988dcc19d1685c",
            ),
            (
                100,
                "1c28735416d320163f56f81bdbb83d651eed508d184e6b8b03662740a533293e",
            ),
        ] {
            let key = vec![b'k'; length];
            assert_eq!(hex(&hmac(&key, b"message")), expected, "a key of {length}");
        }
    }

    #[test]
    fn a_timestamp_s_date_is_its_utc_day() {
        assert_eq!(date(0), "1970-01-01");
        assert_eq!(date(951_782_400), "2000-02-29");
        assert_eq!(date(1_551_113_065), "2019-02-25");
        assert_eq!(date(1_798_761_599), "2026-12-31");
    }
}
