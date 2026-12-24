# toolbox-link-net

Shared encrypted transport, framing, device identity, and LAN discovery layer
for Sean Toolbox cross-machine collaboration (`link`), used by both
`toolbox-kvm` and `toolbox-clipboard`.

## Modules

- `crypto`: `Noise_NNpsk0_25519_ChaChaPoly_BLAKE2s` handshake, zero-copy
  stack-buffered frame encryption/decryption, and `link.key` loading/generation
  (with backward-compatible fallback/migration from legacy `clipboard.key`).
- `frame`: Length-prefixed binary frame reader/writer enforcing message-size
  bounds under the Noise 65,535-byte transport payload cap.
- `identity`: Local device identifier resolution and peer identity helpers.
- `discovery`: Optional LAN UDP broadcast discovery (`24804/udp` by default)
  using HMAC-SHA256 authenticated beacons keyed from `link.key`.

## Key storage

The 32-byte pre-shared key is stored outside `config.json`:

- Linux: `~/.config/sean-toolbox/link.key` (`0600`)
- Windows: `%LOCALAPPDATA%\SeanToolbox\link.key`
- macOS: `~/Library/Application Support/SeanToolbox/link.key`

Create or rotate the key with `sean-toolbox link keygen [--force]`.

## Testing

```sh
cargo test --locked -p toolbox-link-net
```
