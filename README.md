# MaaCloud

Early Rust prototype for local automation nodes. The current library covers
short-lived authenticated packets and durable replay rejection. The example
runs both roles in one process with fresh keys. It does not start a network
listener, install an automation engine or send commands to a game.

## Local smoke test

With the rrwl repository next to this checkout, use two terminals under
the same user and XDG_RUNTIME_DIR. Build with Rust 2024 and SQLite development
headers available.

```sh
# Terminal A
cd ../rrwl
cargo build --release
RRWL_INSTANCE=demo RRWL_LAYOUT=fullscreen target/release/rrwl serve 1280 720
```

```sh
# Terminal B, starting in maacloud
RRWL_INSTANCE=demo cargo run --example rrwl -- ../rrwl/target/release/rrwl
cargo test
```

The only allowed action in this demo is `output.info`. It prints the verified
reply after reopening a temporary SQLite WAL journal and checking rejection
of the same command. The executable path comes from local arguments. No
executable or shell string comes from the packet.

## Protocol boundaries

* Pin the sender's ML-DSA-65 verification key locally. Provision the intended
  recipient's ML-KEM-768 key over a trusted channel. Each endpoint needs
  separate signing and encryption keys. Use unique keys per node.
* The binary packet starts with the NUL-terminated command or result domain,
  a 16-byte ticket ID, two big-endian Unix timestamps (u64 seconds), and a
  1088-byte KEM ciphertext. Authenticate these bytes as AEAD associated data.
  A new ML-KEM encapsulation supplies a fresh 32-byte key **per packet**.
  ChaCha20-Poly1305 uses nonce zero exactly once per key. Never cache or
  reuse this key. Sign the entire header and encrypted body including tag.
  Append the 3309-byte signature. Limit plaintext to 1 MiB.
* Use unique random ticket IDs with a lifetime of at most 60 seconds. A reply
  echoes the original ticket and must arrive within its lifetime. This is
  suitable for immediate acknowledgements. Long tasks need separate events.
* Only pass a trusted local clock and persistent agent database to Inbox.
  An ID is claimed before dispatch, so a crash can lose work. Receipts remain
  in the database. A restored or deleted database loses replay history.
* The format is experimental and has not been independently reviewed.
  Static recipient keys do not provide forward secrecy. Packet sizes, ticket
  IDs and times remain visible. Pairing, revocation, permission policy and
  the relay are still future work.
