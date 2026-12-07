use std::net::Ipv6Addr;

use url::{Host, Url};

use crate::errors::AppError;
use crate::hexutil;

pub const PUBLIC_KEY_BYTES: usize = 32;
pub const PUBLIC_KEY_CHARS: usize = PUBLIC_KEY_BYTES * 2;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ticket {
    pub address: Ipv6Addr,
    pub port: u16,
    pub key: String,
}

impl Ticket {
    /// The `-local-tcp` mapping argument for `yggstack`.
    pub fn local_mapping(&self, local_port: u16) -> String {
        format!("127.0.0.1:{local_port}:[{}]:{}", self.address, self.port)
    }
}

pub fn is_valid_key(key: &str) -> bool {
    key.len() == PUBLIC_KEY_CHARS && key.bytes().all(|byte| byte.is_ascii_hexdigit())
}

pub fn is_valid_address(address: Ipv6Addr) -> bool {
    // 200::/7: the first seven bits are 0000001.
    address.segments()[0] & 0xfe00 == 0x0200
}

/// Ports the yggdrasil-go `AddrForKey` function.
///
/// The address starts with `0x02`, then a u8 holding the number of leading one
/// bits in the bitwise inverse of the key, then the remaining inverse-key bits
/// packed most-significant first.
pub fn addr_for_key(key: &str) -> Result<Ipv6Addr, AppError> {
    if !is_valid_key(key) {
        return Err(AppError::ticket(
            "The public key must be exactly 64 hexadecimal characters.",
        ));
    }
    let bytes = hexutil::decode(key)
        .ok_or_else(|| AppError::ticket("The public key is not valid hexadecimal."))?;
    let mut inverse = [0u8; PUBLIC_KEY_BYTES];
    for (index, byte) in bytes.iter().enumerate() {
        inverse[index] = !byte;
    }

    let mut leading_ones = 0u8;
    let mut bits = Vec::with_capacity(112);
    let mut done = false;
    for index in 0..PUBLIC_KEY_BYTES * 8 {
        let bit = (inverse[index / 8] >> (7 - index % 8)) & 1;
        if !done && bit == 1 {
            leading_ones = leading_ones.saturating_add(1);
            continue;
        }
        if !done {
            done = true;
            continue;
        }
        bits.push(bit);
    }

    let mut address = [0u8; 16];
    address[0] = 0x02;
    address[1] = leading_ones;
    for (index, bit) in bits.iter().take(112).enumerate() {
        if *bit == 1 {
            address[2 + index / 8] |= 0x80 >> (index % 8);
        }
    }
    Ok(Ipv6Addr::from(address))
}

pub fn parse(input: &str) -> Result<Ticket, AppError> {
    let url =
        Url::parse(input.trim()).map_err(|_| AppError::ticket("The ticket is not a valid URL."))?;

    if url.scheme() != "ygg" {
        return Err(AppError::ticket("The ticket must start with ygg://."));
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err(AppError::ticket("The ticket must not contain credentials."));
    }
    if url.path() != "" {
        return Err(AppError::ticket("The ticket must not contain a path."));
    }
    if url.fragment().is_some() {
        return Err(AppError::ticket("The ticket must not contain a fragment."));
    }

    let address = match url.host() {
        Some(Host::Ipv6(address)) => address,
        _ => {
            return Err(AppError::ticket(
                "The ticket host must be a bracketed IPv6 address.",
            ))
        }
    };
    if !is_valid_address(address) {
        return Err(AppError::ticket(
            "The ticket address must belong to the 200::/7 Yggdrasil range.",
        ));
    }

    let port = url
        .port()
        .ok_or_else(|| AppError::ticket("The ticket must include a port."))?;
    if port == 0 {
        return Err(AppError::ticket(
            "The ticket port must be between 1 and 65535.",
        ));
    }

    let mut key = None;
    for (name, value) in url.query_pairs() {
        if name != "key" {
            return Err(AppError::ticket(
                "The ticket contains an unknown query parameter.",
            ));
        }
        if key.is_some() {
            return Err(AppError::ticket("The ticket contains more than one key."));
        }
        key = Some(value.into_owned());
    }
    let key = key.ok_or_else(|| AppError::ticket("The ticket is missing the key parameter."))?;
    if !is_valid_key(&key) {
        return Err(AppError::ticket(
            "The ticket key must be exactly 64 hexadecimal characters.",
        ));
    }
    let key = key.to_ascii_lowercase();

    let derived = addr_for_key(&key)?;
    if derived != address {
        return Err(AppError::ticket(
            "The ticket address does not match its public key.",
        ));
    }

    Ok(Ticket { address, port, key })
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY_ZERO_SEED: &str = "3b6a27bcceb6a42d62a3a8d02a6f0d73653215771de243a63ac048a18b59da29";
    const KEY_ONE_SEED: &str = "8a88e3dd7409f195fd52db2d3cba5d72ca6709bf1d94121bf3748801b40f6f5c";
    const KEY_FIFTEEN_SEED: &str =
        "d9bf2148748a85c89da5aad8ee0b0fc2d105fd39d41a4ae0406e4eabe4caf7dc";

    #[test]
    fn derives_known_addresses_from_yggstack_vectors() {
        assert_eq!(
            addr_for_key(KEY_ZERO_SEED).expect("zero seed").to_string(),
            "202:24ae:c219:8a4a:de94:eae2:b97e:ac87"
        );
        assert_eq!(
            addr_for_key(KEY_ONE_SEED).expect("one seed").to_string(),
            "200:eaee:3845:17ec:1cd4:55a:49a5:868b"
        );
        assert_eq!(
            addr_for_key(KEY_FIFTEEN_SEED)
                .expect("fifteen seed")
                .to_string(),
            "200:4c81:bd6f:16ea:f46e:c4b4:aa4e:23e9"
        );
    }

    #[test]
    fn parses_a_valid_ticket() {
        let ticket = parse(
            "ygg://[202:24ae:c219:8a4a:de94:eae2:b97e:ac87]:4242?key=3B6A27BCCEB6A42D62A3A8D02A6F0D73653215771DE243A63AC048A18B59DA29",
        )
        .expect("valid ticket");
        assert_eq!(ticket.port, 4242);
        assert_eq!(ticket.key, KEY_ZERO_SEED);
        assert_eq!(
            ticket.local_mapping(1234),
            "127.0.0.1:1234:[202:24ae:c219:8a4a:de94:eae2:b97e:ac87]:4242"
        );
    }

    #[test]
    fn rejects_a_mismatched_address() {
        let error = parse(
            "ygg://[200:eaee:3845:17ec:1cd4:55a:49a5:868b]:4242?key=3b6a27bcceb6a42d62a3a8d02a6f0d73653215771de243a63ac048a18b59da29",
        )
        .expect_err("mismatched ticket");
        assert!(error.message.contains("does not match"));
    }

    #[test]
    fn rejects_malformed_tickets() {
        for value in [
            "https://[202:24ae:c219:8a4a:de94:eae2:b97e:ac87]:4242?key=3b6a27bcceb6a42d62a3a8d02a6f0d73653215771de243a63ac048a18b59da29",
            "ygg://202:24ae:c219:8a4a:de94:eae2:b97e:ac87:4242?key=3b6a27bcceb6a42d62a3a8d02a6f0d73653215771de243a63ac048a18b59da29",
            "ygg://[202:24ae:c219:8a4a:de94:eae2:b97e:ac87]?key=3b6a27bcceb6a42d62a3a8d02a6f0d73653215771de243a63ac048a18b59da29",
            "ygg://[202:24ae:c219:8a4a:de94:eae2:b97e:ac87]:4242",
            "ygg://[202:24ae:c219:8a4a:de94:eae2:b97e:ac87]:4242?key=not-a-key",
            "ygg://[202:24ae:c219:8a4a:de94:eae2:b97e:ac87]:4242?key=3b6a27bcceb6a42d62a3a8d02a6f0d73653215771de243a63ac048a18b59da29&x=1",
            "ygg://[202:24ae:c219:8a4a:de94:eae2:b97e:ac87]:4242/path?key=3b6a27bcceb6a42d62a3a8d02a6f0d73653215771de243a63ac048a18b59da29",
            "ygg://[fe80::1]:4242?key=3b6a27bcceb6a42d62a3a8d02a6f0d73653215771de243a63ac048a18b59da29",
        ] {
            assert!(parse(value).is_err(), "{value} must be rejected");
        }
    }
}
