//! A device over iroh, on this machine only: pairing, use and unpairing.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use lim_client::{Client, Endpoint, Update, new_device_key};
use lim_server::{Config, Reach, Server, Settings, demo};

fn wait(client: &mut Client, what: impl Fn(&Update) -> bool) -> Update {
    let started = Instant::now();
    loop {
        if let Some(update) = client.poll().into_iter().find(&what) {
            return update;
        }
        assert!(
            started.elapsed() < Duration::from_secs(20),
            "nothing came of it"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn connect(url: &str, token: &str, key: [u8; 32]) -> Client {
    let endpoint = Endpoint {
        url: url.into(),
        token: token.into(),
        client: "test phone".into(),
    };
    Client::connect_remote(endpoint, key, Box::new(|| {})).unwrap()
}

#[test]
fn a_device_pairs_reconnects_and_is_unpaired() {
    pairs_reconnects_and_is_unpaired(Reach::Local);
}

#[test]
#[ignore = "goes through n0's public relay and address lookup"]
fn a_device_does_the_same_over_the_public_relay() {
    pairs_reconnects_and_is_unpaired(Reach::Anywhere);
}

fn pairs_reconnects_and_is_unpaired(reach: Reach) {
    let dir = tempfile::tempdir().unwrap();
    let data_dir = dir.path().to_path_buf();
    let server = Server::open(
        Config {
            data_dir: data_dir.clone(),
            listen: ([127, 0, 0, 1], 0).into(),
            token: "the-token".into(),
            settings: Settings::default(),
            mcp_command: None,
            unavailable: BTreeMap::new(),
        },
        demo::harnesses(),
    )
    .unwrap();
    let net = server.start_net_reaching(reach).unwrap();
    // Nothing is paired and nothing is waiting, so nothing listens.
    std::thread::sleep(Duration::from_secs(1));
    assert!(net.remote_address().is_none());

    let invite = lim_server::invite(&data_dir, Duration::ZERO).unwrap();
    let started = Instant::now();
    let address = loop {
        if let Some(address) = net.remote_address() {
            break address;
        }
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "did not listen"
        );
        std::thread::sleep(Duration::from_millis(20));
    };
    let url = if reach == Reach::Local {
        let socket = address.ip_addrs().next().unwrap();
        format!("iroh://{}?relay=none&addr={socket}", invite.id)
    } else {
        // The relay takes a moment; the id alone works once it is looked up.
        let relay = loop {
            let address = net.remote_address().unwrap();
            if let Some(relay) = address.relay_urls().next() {
                break relay.to_string();
            }
            assert!(started.elapsed() < Duration::from_secs(20), "no relay");
            std::thread::sleep(Duration::from_millis(100));
        };
        format!("iroh://{}?relay={relay}", invite.id)
    };

    // Neither the token nor a guess pairs a device.
    let mut stranger = connect(&url, "the-token", new_device_key());
    wait(&mut stranger, |u| matches!(u, Update::Refused { .. }));

    let key = new_device_key();
    let mut phone = connect(&url, &invite.secret, key);
    wait(&mut phone, |u| matches!(u, Update::Connected));
    assert_eq!(lim_server::devices(&data_dir)[0].name, "test phone");
    drop(phone);

    let mut phone = connect(&url, "", key);
    wait(&mut phone, |u| matches!(u, Update::Connected));

    lim_server::unpair(&data_dir, &lim_server::devices(&data_dir)[0].id).unwrap();
    wait(&mut phone, |u| matches!(u, Update::Disconnected));
}
