//! The code one person sends to the other: key, secret and relay. No IP address.
//! Only for the probe; the real invitation is `mixtape_room::invite`.

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Code {
    pub key: [u8; 32],
    pub secret: [u8; 16],
    pub relay: Option<String>,
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|b| format!("{b:02x}")).collect()
}

fn unhex(s: &str) -> Option<Vec<u8>> {
    if !s.is_ascii() || !s.len().is_multiple_of(2) {
        return None;
    }
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).ok())
        .collect()
}

impl Code {
    pub fn encode(&self) -> String {
        let relay = self.relay.as_deref().unwrap_or("");
        format!(
            "mx-{}-{}-{}",
            hex(&self.key),
            hex(&self.secret),
            hex(relay.as_bytes())
        )
    }

    /// Messengers add spaces and line breaks: they are ignored.
    pub fn decode(s: &str) -> Option<Self> {
        let s: String = s.chars().filter(|c| !c.is_whitespace()).collect();
        let mut parts = s.split('-');
        if parts.next()? != "mx" {
            return None;
        }
        let key = unhex(parts.next()?)?.try_into().ok()?;
        let secret = unhex(parts.next()?)?.try_into().ok()?;
        let relay = String::from_utf8(unhex(parts.next()?)?).ok()?;
        if parts.next().is_some() {
            return None;
        }
        Some(Self {
            key,
            secret,
            relay: (!relay.is_empty()).then_some(relay),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_and_damage() {
        for relay in [None, Some("https://relay.example./".to_string())] {
            let c = Code {
                key: [1; 32],
                secret: [254; 16],
                relay,
            };
            let s = c.encode();
            assert_eq!(Code::decode(&s), Some(c.clone()));
            assert_eq!(
                Code::decode(&format!(" {}\r\n{} ", &s[..40], &s[40..])),
                Some(c)
            );
            assert_eq!(Code::decode(&s[1..]), None);
            assert_eq!(Code::decode(&format!("{s}-00")), None);
        }
        for bad in [
            "",
            "mx",
            "mx-00-00-",
            "mx-zz-zz-zz",
            "привет",
            "mx-я0-00-00",
        ] {
            assert_eq!(Code::decode(bad), None, "{bad}");
        }
    }
}
