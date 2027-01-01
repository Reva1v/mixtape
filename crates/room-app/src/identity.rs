//! Who this device is to a room, and what it remembers between rooms (specs/024). A device that
//! comes again to the same room is the same member; two rooms cannot tell that it is one device.

use mixtape_core::AppError;
use mixtape_library::{Db, settings};
use mixtape_room::invite::Invite;
use mixtape_room_link::Identity;
use sha2::{Digest, Sha256};

/// Random bytes of this device. They never leave it.
const SEED: &str = "room_seed";
const ASK_FIRST: &str = "room_ask_first";

fn seed(db: &Db) -> Result<[u8; 32], AppError> {
    if let Ok(Some(seed)) = settings::get::<[u8; 32]>(db, SEED) {
        return Ok(seed);
    }
    let mut seed = [0; 32];
    getrandom::fill(&mut seed).map_err(super::internal)?;
    if let Err(e) = settings::set(db, SEED, &seed) {
        // He gets in all the same, as somebody new.
        tracing::warn!(error = %e, "this device's room identity was not kept");
    }
    Ok(seed)
}

/// This device's key for the room of `invite`. Blocking: reads the library.
pub fn of(db: &Db, invite: &Invite) -> Result<Identity, AppError> {
    let mut hash = Sha256::new();
    hash.update(b"mixtape room identity 1");
    hash.update(seed(db)?);
    hash.update(invite.host_key);
    hash.update(invite.secret);
    Ok(Identity(hash.finalize().into()))
}

/// Whether the host lets every new person in by hand. Off until he turns it on.
pub fn asks_first(db: &Db) -> bool {
    settings::get_or(db, ASK_FIRST, false).unwrap_or(false)
}

pub fn set_asks_first(db: &Db, on: bool) {
    if let Err(e) = settings::set(db, ASK_FIRST, &on) {
        tracing::warn!(error = %e, "the room's door setting was not kept");
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::side;
    use super::*;

    fn invite(host: u8, secret: u8) -> Invite {
        Invite { host_key: [host; 32], secret: [secret; 16], relay: None, host_name: None, hidden: true }
    }

    #[test]
    fn a_device_is_the_same_in_one_room_and_another_in_the_next() {
        let (a, _rx, _deck) = side(0..1);
        let (b, _rx, _deck) = side(0..1);
        let mine = of(&a.db, &invite(1, 1)).unwrap().0;
        assert_eq!(mine, of(&a.db, &invite(1, 1)).unwrap().0);
        for other in [of(&a.db, &invite(2, 1)), of(&a.db, &invite(1, 2)), of(&b.db, &invite(1, 1))] {
            assert_ne!(mine, other.unwrap().0);
        }
        assert_ne!(mine, seed(&a.db).unwrap(), "the seed itself is not used");
    }

    #[test]
    fn a_damaged_seed_is_replaced() {
        let (a, _rx, _deck) = side(0..1);
        settings::set(&a.db, SEED, &"nonsense").unwrap();
        let mine = of(&a.db, &invite(1, 1)).unwrap().0;
        assert_eq!(mine, of(&a.db, &invite(1, 1)).unwrap().0);
    }
}
