//! Checks with six digits that a phone knows the real keys of a machine.
//!
//! Six digits made from public keys alone could be matched by trying about a million keys. So the host first commits to a
//! random number, the phone then sends its own, and only after that the host shows its number. Nobody in between can
//! choose keys after seeing the other side's number.
//!
//! The digits cover the keys as each side sees them. A machine in between that uses its own keys makes them differ. One
//! that only passes the real keys on changes nothing, and the phone then has the real keys.

use crate::pen::identity::{fill_random, node_id, valid_x25519_public};
use crate::pen::noise::pair_code;
use crate::secret_seal::{SealError, Writer};
use sha2::{Digest, Sha256};
use thiserror::Error;

const PURPOSE_COMMIT: &str = "goat2.machine-check.v1.commit";
const PURPOSE_CODE: &str = "goat2.machine-check.v1.code";
/// Longest id of a run.
pub const MAX_RUN_ID_BYTES: usize = 64;

/// Why a check stopped. No variant carries input.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum CheckError {
    #[error("machine check: the keys are not the ones this phone saved")]
    OtherMachine,
    #[error("machine check: the machine changed its number")]
    BadCommit,
    #[error("machine check: malformed content")]
    Malformed,
    #[error("machine check: no random numbers from the system")]
    Random,
}

impl From<SealError> for CheckError {
    fn from(_: SealError) -> Self {
        Self::Malformed
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MachineKeys {
    pub sign_pub: [u8; 32],
    pub noise_pub: [u8; 32],
}

/// The host's first message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Opening {
    pub run_id: String,
    pub keys: MachineKeys,
    pub commit: [u8; 32],
}

fn random() -> Result<[u8; 32], CheckError> {
    let mut out = [0u8; 32];
    fill_random(&mut out).map_err(|_| CheckError::Random)?;
    Ok(out)
}

fn base(purpose: &str, run_id: &str, keys: &MachineKeys) -> Result<Writer, CheckError> {
    if run_id.is_empty() || run_id.len() > MAX_RUN_ID_BYTES {
        return Err(CheckError::Malformed);
    }
    let mut writer = Writer::new(purpose)?;
    writer.field(1, Some(run_id.as_bytes()))?;
    writer.field(2, Some(&keys.sign_pub))?;
    writer.field(3, Some(&keys.noise_pub))?;
    Ok(writer)
}

fn commit_to(
    run_id: &str,
    keys: &MachineKeys,
    host_nonce: &[u8; 32],
) -> Result<[u8; 32], CheckError> {
    let mut writer = base(PURPOSE_COMMIT, run_id, keys)?;
    writer.field(4, Some(host_nonce))?;
    Ok(Sha256::digest(writer.bytes()).into())
}

fn digits(
    run_id: &str,
    keys: &MachineKeys,
    phone_noise_pub: &[u8; 32],
    host_nonce: &[u8; 32],
    phone_nonce: &[u8; 32],
) -> Result<String, CheckError> {
    let mut writer = base(PURPOSE_CODE, run_id, keys)?;
    writer.field(4, Some(phone_noise_pub))?;
    writer.field(5, Some(host_nonce))?;
    writer.field(6, Some(phone_nonce))?;
    Ok(pair_code(&Sha256::digest(writer.bytes())))
}

/// The host's side of one run. [Self::reveal] takes it by value, so one run answers one number.
pub struct HostRun {
    run_id: String,
    keys: MachineKeys,
    phone_noise_pub: [u8; 32],
    nonce: [u8; 32],
}

impl HostRun {
    pub fn start(
        run_id: &str,
        keys: MachineKeys,
        phone_noise_pub: [u8; 32],
    ) -> Result<(Self, Opening), CheckError> {
        Self::start_with(run_id, keys, phone_noise_pub, random()?)
    }

    fn start_with(
        run_id: &str,
        keys: MachineKeys,
        phone_noise_pub: [u8; 32],
        nonce: [u8; 32],
    ) -> Result<(Self, Opening), CheckError> {
        let opening = Opening {
            run_id: run_id.to_owned(),
            keys,
            commit: commit_to(run_id, &keys, &nonce)?,
        };
        let run = Self {
            run_id: run_id.to_owned(),
            keys,
            phone_noise_pub,
            nonce,
        };
        Ok((run, opening))
    }

    /// The host's number for the phone, and the digits for the host's own window.
    pub fn reveal(self, phone_nonce: &[u8; 32]) -> Result<([u8; 32], String), CheckError> {
        let code = digits(
            &self.run_id,
            &self.keys,
            &self.phone_noise_pub,
            &self.nonce,
            phone_nonce,
        )?;
        Ok((self.nonce, code))
    }
}

/// The phone's side of one run.
pub struct PhoneRun {
    opening: Opening,
    phone_noise_pub: [u8; 32],
    nonce: [u8; 32],
}

impl PhoneRun {
    /// `node_id` and `noise_pub` are the ones this phone saved for the machine.
    pub fn accept(
        opening: Opening,
        saved_node_id: &str,
        saved_noise_pub: &[u8; 32],
        phone_noise_pub: [u8; 32],
    ) -> Result<Self, CheckError> {
        Self::accept_with(
            opening,
            saved_node_id,
            saved_noise_pub,
            phone_noise_pub,
            random()?,
        )
    }

    fn accept_with(
        opening: Opening,
        saved_node_id: &str,
        saved_noise_pub: &[u8; 32],
        phone_noise_pub: [u8; 32],
        nonce: [u8; 32],
    ) -> Result<Self, CheckError> {
        if node_id(&opening.keys.sign_pub) != saved_node_id
            || opening.keys.noise_pub != *saved_noise_pub
            || !valid_x25519_public(saved_noise_pub)
        {
            return Err(CheckError::OtherMachine);
        }
        base(PURPOSE_COMMIT, &opening.run_id, &opening.keys)?;
        Ok(Self {
            opening,
            phone_noise_pub,
            nonce,
        })
    }

    pub fn run_id(&self) -> &str {
        &self.opening.run_id
    }

    /// Sent only after the host committed.
    pub fn nonce(&self) -> &[u8; 32] {
        &self.nonce
    }

    /// The digits to compare, once the host's number fits its commitment.
    pub fn reveal(&self, host_nonce: &[u8; 32]) -> Result<String, CheckError> {
        let Opening {
            run_id,
            keys,
            commit,
        } = &self.opening;
        if commit_to(run_id, keys, host_nonce)? != *commit {
            return Err(CheckError::BadCommit);
        }
        digits(run_id, keys, &self.phone_noise_pub, host_nonce, &self.nonce)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pen::identity::PenIdentity;

    const PHONE: [u8; 32] = [9; 32];

    fn machine(seed: u8) -> (PenIdentity, MachineKeys) {
        let id = PenIdentity::from_seeds([seed; 32], [seed + 100; 32]).unwrap();
        let keys = MachineKeys {
            sign_pub: *id.sign_pub(),
            noise_pub: *id.noise_pub(),
        };
        (id, keys)
    }

    fn accept(opening: Opening, saved: &PenIdentity) -> Result<PhoneRun, CheckError> {
        PhoneRun::accept(opening, &saved.node_id(), saved.noise_pub(), PHONE)
    }

    #[test]
    fn both_sides_see_the_same_digits() {
        let (id, keys) = machine(1);
        let (host, opening) = HostRun::start("run", keys, PHONE).unwrap();
        let phone = accept(opening, &id).unwrap();
        let (nonce, shown) = host.reveal(phone.nonce()).unwrap();
        assert_eq!(phone.reveal(&nonce).unwrap(), shown);
        assert!(shown.len() == 6 && shown.bytes().all(|b| b.is_ascii_digit()));
    }

    #[test]
    fn every_input_changes_the_digits() {
        let (_, keys) = machine(1);
        let (_, other) = machine(2);
        let mixed = MachineKeys {
            noise_pub: other.noise_pub,
            ..keys
        };
        let code = |run: &str, keys, phone, host, nonce| {
            digits(run, &keys, &[phone; 32], &[host; 32], &[nonce; 32]).unwrap()
        };
        let base = code("run", keys, 9, 5, 6);
        for changed in [
            code("ruN", keys, 9, 5, 6),
            code("run", other, 9, 5, 6),
            code("run", mixed, 9, 5, 6),
            code("run", keys, 8, 5, 6),
            code("run", keys, 9, 4, 6),
            code("run", keys, 9, 5, 7),
        ] {
            assert_ne!(changed, base);
        }
    }

    #[test]
    fn a_machine_in_between_with_its_own_keys_is_refused_or_shows_other_digits() {
        let (target, target_keys) = machine(1);
        let (_, middle_keys) = machine(2);
        // The phone saved the target: the middle's keys, or one of them, are refused before a number is sent.
        for keys in [
            middle_keys,
            MachineKeys {
                noise_pub: middle_keys.noise_pub,
                ..target_keys
            },
            MachineKeys {
                sign_pub: middle_keys.sign_pub,
                ..target_keys
            },
        ] {
            let (_, opening) = HostRun::start("run", keys, PHONE).unwrap();
            assert_eq!(
                accept(opening, &target).err(),
                Some(CheckError::OtherMachine)
            );
        }
        // The phone saved the middle as the target: the digits differ, whatever the middle passes on.
        let (middle, _) = machine(2);
        let nonce = [5; 32];
        let (target_run, _) = HostRun::start_with("run", target_keys, PHONE, nonce).unwrap();
        let (_, opening) = HostRun::start_with("run", middle_keys, PHONE, nonce).unwrap();
        let phone = accept(opening, &middle).unwrap();
        let (_, on_target) = target_run.reveal(phone.nonce()).unwrap();
        assert_ne!(phone.reveal(&nonce).unwrap(), on_target);
    }

    #[test]
    fn a_number_that_was_changed_after_the_commitment_is_refused() {
        let (id, keys) = machine(1);
        let (_, opening) = HostRun::start("run", keys, PHONE).unwrap();
        let phone = accept(opening, &id).unwrap();
        assert_eq!(phone.reveal(&[7; 32]), Err(CheckError::BadCommit));
    }

    #[test]
    fn a_run_id_has_a_size() {
        let (_, keys) = machine(1);
        for bad in [String::new(), "r".repeat(MAX_RUN_ID_BYTES + 1)] {
            assert!(HostRun::start(&bad, keys, PHONE).is_err());
        }
    }
}
