//! SSRF korumasi: crawler private/internal adreslere asla baglanmaz.
//! DNS cozumleme yapilir, cozulen IP'ler dogrulanir ve baglanti
//! dogrulanmis IP'ye sabitlenir (reqwest resolve_to_addrs).

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};

/// IP private/internal adres mi? (SSRF korumasi)
pub fn ip_is_private(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => ipv4_is_private(v4),
        IpAddr::V6(v6) => ipv6_is_private(v6),
    }
}

fn ipv4_is_private(v: Ipv4Addr) -> bool {
    let o = v.octets();
    v.is_loopback()            // 127.0.0.0/8
        || v.is_unspecified()  // 0.0.0.0
        || v.is_private()      // 10/8, 172.16/12, 192.168/16
        || v.is_link_local()   // 169.254/16
        || v.is_broadcast()    // 255.255.255.255
        || (o[0] == 100 && (o[1] & 0xC0) == 64) // 100.64/10 CGNAT
        || (o[0] == 192 && o[1] == 0 && o[2] == 2) // TEST-NET-1
        || (o[0] == 198 && (o[1] & 0xFE) == 18)   // benchmark
        || (o[0] == 224 || o[0] == 239)           // multicast
        || o[0] >= 240                            // reserved
}

fn ipv6_is_private(v: Ipv6Addr) -> bool {
    let seg = v.segments();
    v.is_loopback()                    // ::1
        || v.is_unspecified()          // ::
        || (seg[0] & 0xfe00) == 0xfc00 // fc00::/7 unique local
        || (seg[0] & 0xffc0) == 0xfe80 // fe80::/10 link local
        || (seg[0] & 0xff00) == 0xff00 // multicast
        || (seg[0] == 0x64 && seg[1] == 0xff9b) // ::ffff:0:0/96 mapped-v4 asagi
        || is_ipv4_mapped_private(v)
}

fn is_ipv4_mapped_private(v: Ipv6Addr) -> bool {
    let seg = v.segments();
    // ::ffff:a.b.c.d
    if seg[0..5].iter().all(|s| *s == 0) && seg[5] == 0xffff {
        let v4 = Ipv4Addr::new(
            (seg[6] >> 8) as u8,
            seg[6] as u8,
            (seg[7] >> 8) as u8,
            seg[7] as u8,
        );
        return ipv4_is_private(v4);
    }
    false
}

/// Host adini cozumle ve tum cozumlenen IP'lerin gvenli olmasini dogrula.
/// Ilk gvenli SocketAddr dondurulur (baglanti bu IP'ye sabitlenir).
pub async fn resolve_validated(host: &str, port: u16) -> Result<SocketAddr, String> {
    let h = host.trim_end_matches('.');
    if h.eq_ignore_ascii_case("localhost") || h.is_empty() {
        return Err(format!("SSRF: engellenmis host '{}'", h));
    }
    // Ham IP adresi dogrudan yazilmissa
    if let Ok(ip) = h.parse::<IpAddr>() {
        if ip_is_private(ip) {
            return Err(format!("SSRF: private IP {}", ip));
        }
        return Ok(SocketAddr::new(ip, port));
    }
    let addrs: Vec<SocketAddr> = tokio::net::lookup_host((h, port))
        .await
        .map_err(|e| format!("DNS cozumleme hatasi {}: {}", h, e))?
        .collect();
    if addrs.is_empty() {
        return Err(format!("DNS bos yanit: {}", h));
    }
    for a in &addrs {
        if ip_is_private(a.ip()) {
            return Err(format!(
                "SSRF: {} cozumlemesi private IP'e isaret ediyor: {}",
                h,
                a.ip()
            ));
        }
    }
    Ok(addrs[0])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn private_v4_detected() {
        for s in [
            "127.0.0.1", "10.0.0.1", "172.16.5.5", "192.168.1.1", "169.254.1.1",
            "0.0.0.0", "100.64.0.1",
        ] {
            let ip: IpAddr = s.parse().unwrap();
            assert!(ip_is_private(ip), "{} private olmali", s);
        }
        for s in ["8.8.8.8", "1.1.1.1", "93.184.216.34"] {
            let ip: IpAddr = s.parse().unwrap();
            assert!(!ip_is_private(ip), "{} public olmali", s);
        }
    }

    #[test]
    fn private_v6_detected() {
        for s in ["::1", "fe80::1", "fc00::1", "fd12::1", "::ffff:127.0.0.1", "::ffff:10.0.0.5"] {
            let ip: IpAddr = s.parse().unwrap();
            assert!(ip_is_private(ip), "{} private olmali", s);
        }
        let ip: IpAddr = "2606:4700::1111".parse().unwrap();
        assert!(!ip_is_private(ip));
    }

    #[tokio::test]
    async fn resolves_real_host() {
        // gercek DNS sorgusu - cevrimdisi ortamda hata mesaji donmeli, panic yok
        let r = resolve_validated("example.com", 80).await;
        assert!(r.is_ok());
        let r = resolve_validated("localhost", 80).await;
        assert!(r.is_err());
    }
}
