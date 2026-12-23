// SPDX-License-Identifier: AGPL-3.0-only
//! Input to a room's admission (`quorum_mls::admission`): join requests, Welcomes and group
//! messages, from raw bytes, altered genuine messages and, for requests, anything a link holder
//! might seal. Nothing panics and nothing altered is accepted.
//!
//! Genuine messages are fresh per process, so a saved input replays the edits, not the bytes.
#![no_main]

use std::collections::HashMap;

use aes_gcm::aead::{Aead, Payload};
use aes_gcm::{Aes256Gcm, KeyInit};
use hkdf::Hkdf;
use libfuzzer_sys::fuzz_target;
use openmls::prelude::tls_codec::Serialize as _;
use openmls::prelude::*;
use openmls_basic_credential::SignatureKeyPair;
use openmls_libcrux_crypto::Provider;
use openmls_traits::OpenMlsProvider;
use quorum_invite::{Invitation, RANDOM_LEN};
use quorum_mls::admission::{self, CHALLENGE_LEN, Challenges, SUITE};
use sha2::Sha256;

type Stored = HashMap<Vec<u8>, Vec<u8>>;

struct Party {
    provider: Provider,
    signer: SignatureKeyPair,
    credential: CredentialWithKey,
}

impl Party {
    fn new(name: &str) -> Self {
        let provider = Provider::new().expect("provider");
        let signer = SignatureKeyPair::new(SUITE.signature_algorithm()).expect("signer");
        let credential = CredentialWithKey {
            credential: BasicCredential::new(name.as_bytes().to_vec()).into(),
            signature_key: signer.to_public_vec().into(),
        };
        Self { provider, signer, credential }
    }

    fn package(&self) -> KeyPackage {
        KeyPackage::builder()
            .build(SUITE, &self.provider, &self.signer, self.credential.clone())
            .expect("key package")
            .key_package()
            .clone()
    }

    fn stored(&self) -> Stored {
        self.provider.storage().values.read().expect("storage").clone()
    }
}

fn restore(provider: &Provider, stored: &Stored) {
    *provider.storage().values.write().expect("storage") = stored.clone();
}

struct Door {
    invitation: Invitation,
    key_package: Vec<u8>,
    /// A newcomer waiting for a Welcome.
    newcomer: Party,
    waiting: Stored,
    welcome: Vec<u8>,
    /// A member yet to see the commit.
    member: Party,
    before: Stored,
    commit: Vec<u8>,
}

impl Door {
    fn new() -> Self {
        let invitation = Invitation::new(&[7; RANDOM_LEN]);
        let creator = Party::new("alice");
        let mut group = admission::create(
            &creator.provider,
            &creator.signer,
            creator.credential.clone(),
            &invitation,
        )
        .expect("room");
        let mut challenges = Challenges::new();
        let mut admit = |who: &Party, package: KeyPackage| {
            let challenge = challenges.give(&creator.provider, 0).expect("challenge");
            let request = admission::seal_request(&who.provider, &invitation, &challenge, &package)
                .expect("request");
            let package = admission::open_request(
                &creator.provider,
                &invitation,
                &mut challenges,
                0,
                &request,
            )
            .expect("opens");
            let addition = admission::add(
                &creator.provider,
                &creator.signer,
                &mut group,
                &invitation,
                package,
            )
            .expect("added");
            group.merge_pending_commit(&creator.provider).expect("merged");
            addition
        };
        let member = Party::new("bob");
        let addition = admit(&member, member.package());
        admission::join(&member.provider, &invitation, &addition.welcome).expect("joins");
        let before = member.stored();
        let newcomer = Party::new("carol");
        let package = newcomer.package();
        let key_package = package.tls_serialize_detached().expect("bytes");
        let waiting = newcomer.stored();
        let addition = admit(&newcomer, package);
        Self {
            invitation,
            key_package,
            newcomer,
            waiting,
            welcome: addition.welcome,
            member,
            before,
            commit: addition.commit,
        }
    }

    /// Whether the request `make` builds around an open challenge is accepted.
    fn opens_with(&self, make: impl FnOnce(&[u8; CHALLENGE_LEN]) -> Vec<u8>) -> bool {
        let mut challenges = Challenges::new();
        let provider = &self.member.provider;
        let challenge = challenges.give(provider, 0).expect("challenge");
        let request = make(&challenge);
        admission::open_request(provider, &self.invitation, &mut challenges, 0, &request).is_ok()
    }

    fn opens(&self, request: &[u8]) -> bool {
        self.opens_with(|_| request.to_vec())
    }

    /// Whether `after`, sealed behind a challenge as a link holder would, is accepted.
    fn opens_sealed(&self, after: &[u8]) -> bool {
        self.opens_with(|challenge| {
            let mut plain = [&challenge[..], after].concat();
            plain.resize((12 + plain.len() + 16).div_ceil(1024) * 1024 - 12 - 16, 0);
            self.sealed(&plain)
        })
    }

    /// Independent implementation of sealing under the invitation.
    fn sealed(&self, plain: &[u8]) -> Vec<u8> {
        let room = self.invitation.room();
        let mut key = [0; 32];
        Hkdf::<Sha256>::new(Some(room.as_bytes()), self.invitation.secret())
            .expand(b"quorum join request v1", &mut key)
            .expect("key");
        let nonce = [9; 12];
        let aad = [&b"quorum join request v1"[..], room.as_bytes()].concat();
        let sealed = Aes256Gcm::new(&key.into())
            .encrypt(&nonce.into(), Payload { msg: plain, aad: &aad })
            .expect("sealed");
        [&nonce[..], &sealed].concat()
    }

    fn joins(&self, welcome: &[u8]) -> bool {
        restore(&self.newcomer.provider, &self.waiting);
        admission::join(&self.newcomer.provider, &self.invitation, welcome).is_ok()
    }

    fn receives(&self, message: &[u8]) -> bool {
        restore(&self.member.provider, &self.before);
        let id = GroupId::from_slice(self.invitation.room().as_bytes());
        let mut group =
            MlsGroup::load(self.member.provider.storage(), &id).expect("storage").expect("group");
        admission::receive_commit(&self.member.provider, &mut group, &self.invitation, message)
            .is_ok()
    }
}

/// `genuine` with the edits applied; `None` if unchanged.
fn changed(genuine: &[u8], edits: &[u8]) -> Option<Vec<u8>> {
    let mut bytes = genuine.to_vec();
    for edit in edits.chunks_exact(3) {
        let at = usize::from(u16::from_le_bytes([edit[0], edit[1]])) % bytes.len();
        bytes[at] ^= edit[2];
    }
    (bytes != genuine).then_some(bytes)
}

thread_local! {
    static DOOR: Door = {
        let door = Door::new();
        // Control: the genuine request is accepted.
        assert!(door.opens_sealed(&door.key_package));
        assert!(door.joins(&door.welcome));
        assert!(door.receives(&door.commit));
        door
    };
}

fuzz_target!(|input: (u8, Vec<u8>)| {
    let (entrance, data) = input;
    DOOR.with(|door| match entrance % 7 {
        0 => assert!(!door.opens(&data)),
        1 => assert!(!door.joins(&data)),
        2 => assert!(!door.receives(&data)),
        3 => assert!(!door.opens_sealed(&data)),
        4 => {
            if let Some(package) = changed(&door.key_package, &data) {
                assert!(!door.opens_sealed(&package));
            }
        }
        5 => {
            if let Some(welcome) = changed(&door.welcome, &data) {
                assert!(!door.joins(&welcome));
            }
        }
        _ => {
            if let Some(commit) = changed(&door.commit, &data) {
                assert!(!door.receives(&commit));
            }
        }
    });
});
