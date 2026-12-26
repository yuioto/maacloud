## Protocol boundaries

* [Optional agent grants](agents.md) use separate signing and encryption
  identities. Verify authority from the node's pinned key. Treat routing
  hints and model output as untrusted. Isolate the responder service
  from the relay and never install a client profile on either service.
* Model assistance and visual recovery are separate opt-ins. Permitted
  screen crops leave the node in delegated mode. The recipient can read
  or retain them. Prefer observation only, restrict regions to non-sensitive
  content and never grant account, purchase or confirmation targets.
  The same pixels can have different meanings in different game states.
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
  IDs and times remain visible.
* The relay can delay, suppress, replay or inspect timing and length metadata.
  A bearer credential controls routing only. The agent verifies the pinned
  ML-DSA signature and decrypts the message before using local policy.
  A valid client key has operator access on that node. Each node has a
  separate client key and one locally selected runtime.
* Keep the client keys on the trusted signing host for the UI and CLI.
  The local UI serves embedded assets
  and signs actions on authenticated loopback requests with a matching
  Origin and Host. Never share its URL, session token, profiles or terminal
  logs. A compromised endpoint can still act as that operator.
* A [fleet](workers.md) sees timing and capacity metadata. A malicious
  relay can trigger extra cold starts or suppress a wake. Configure hard
  limits outside the relay. The Kubernetes scaler needs workload creation
  privileges in the worker namespace. Keep it separate from the public
  coordinator. Trust the worker host with local account data.
* The signed offer grants one WebRTC peer up to 300 seconds of viewing or
  manual control. Offer and answer include the DTLS fingerprints inside
  encrypted, signed envelopes. Media and individual input events use WebRTC
  DTLS-SRTP and SCTP/DTLS. There is no post-quantum handshake for those
  browser channels and no separate ML-DSA signature per mouse movement.
* Project binaries, resource packages and native libraries are trusted node
  software. Worker process separation helps recover from faults. It provides
  no OS sandbox. Use an unprivileged account, private directories and local
  policy, especially when enabling custom agents or running multiple users.
* A game profile is executable configuration. Protect its file and parent
  directory, the executable, working directory and environment overrides.
  Only the local operator selects the profile. Signed desktop jobs may
  trigger that launch when no matching window exists. Use a dedicated
  display. A window title or a predicted rrwl ID cannot authenticate a client.
* Report issues privately to the repository owner. Do not include live
  credentials, game data or screenshots in public reports.
