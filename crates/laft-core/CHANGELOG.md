
## [0.1.0] - 2026-12-15

### ⛰️  Features

- *(build)* [**breaking**] Record captured overlay provenance - ([bd01a50](https://github.com/laft-linux/laft/commit/bd01a50d249052d089b11fe4bf9f4af5c22bdad3))
- *(core)* Expose the static account names - ([8873743](https://github.com/laft-linux/laft/commit/887374382c12f5a2e42e8abea4a9a439bcebc8f9))
- *(core)* Serialize package references and SHA-256 hashes as text - ([323c24b](https://github.com/laft-linux/laft/commit/323c24b0b8102f4f25cce2e6e415e0e4d0927573))
- *(core)* List the files each trigger generates - ([ddcccff](https://github.com/laft-linux/laft/commit/ddcccffbb8395b65c5fdea4580e5c134595a3715))
- *(core)* Add the trigger table and file capability parser - ([943f2a4](https://github.com/laft-linux/laft/commit/943f2a473126f8de9f8993f172b9bac6b3a7c9c9))
- *(core)* Export the serde text form macro - ([3f8d1b9](https://github.com/laft-linux/laft/commit/3f8d1b9f1fb6232117977be48345c03794cf34b0))
- *(core)* Match versions against dependency constraints - ([d7736d8](https://github.com/laft-linux/laft/commit/d7736d8d1e106140429eb63356f78c634d66869e))
- *(core)* Add dependency grammar, system accounts and serde - ([54c4111](https://github.com/laft-linux/laft/commit/54c4111c9722d42b45eb2432c398047be54246c1))
- *(core)* Add package identifiers, hashes and canonical JSON - ([f830bb4](https://github.com/laft-linux/laft/commit/f830bb4b63675bb4a5595fb6dbdd3d3735e429d0))
- *(pkg)* Parse architectures from their text form - ([0528ac1](https://github.com/laft-linux/laft/commit/0528ac155d2117917624ab42ef97ee80a849ca00))
- Option constraints in the dependency grammar - ([3a40e45](https://github.com/laft-linux/laft/commit/3a40e450fa7824d3aee3dcbdd0d356971fd9749f))
- Package options in recipes, metadata and build keys - ([88fbc39](https://github.com/laft-linux/laft/commit/88fbc3920a0717c058904dc7820a1acc5cef3e69))

### 🐛 Bug Fixes

- *(activate)* Reject unknown LUKS options when reading the config - ([7a9ea28](https://github.com/laft-linux/laft/commit/7a9ea28eb539b1430083201a9b153dc097828988))
- *(boot)* Read boot.json through one shared lenient definition - ([27a30a4](https://github.com/laft-linux/laft/commit/27a30a46a5baffb6d6aeeb2a2ab0db89c68026a6))
- *(builds)* Treat each option set and variant as its own package - ([2fb0744](https://github.com/laft-linux/laft/commit/2fb07446393832e17ffb9264336eefc870ceec29))
- *(config)* Redact secrets from generation records - ([5f688ce](https://github.com/laft-linux/laft/commit/5f688cef9d24945d92a9e7b076042a12275c53ec))
- *(core)* Add the laft-build account to the static registry - ([30c4aff](https://github.com/laft-linux/laft/commit/30c4aff96f0361d6665fc7c610f3b271132a50b5))
- *(core)* Reject repeated options in a constraint list - ([ffd21f6](https://github.com/laft-linux/laft/commit/ffd21f69ad752adc74f35d0b1536adae3e0349ec))
- *(core)* Refuse device paths without a device name - ([3f3f5b4](https://github.com/laft-linux/laft/commit/3f3f5b49898a8425934e2b4a3a949ec5f5e0f182))
- *(core)* Require the boot state version and keep error causes - ([09b86c9](https://github.com/laft-linux/laft/commit/09b86c92878bda9ec96b6671663a57682b7871ae))
- *(core)* Bound timestamps to the year 9999 - ([f66ad81](https://github.com/laft-linux/laft/commit/f66ad811e8d1ead4688322374e8cde9c9681416a))
- *(core)* Keep version constraint lists non-empty - ([d833003](https://github.com/laft-linux/laft/commit/d83300347dfde966898689a16aa6e175793950d7))
- *(core)* Name the canonical integer rule and tokenize safely - ([9a7db53](https://github.com/laft-linux/laft/commit/9a7db53245347e6d1f1de3f66f7df1e2b7e6644a))
- *(core)* Keep canonical JSON a fixed point - ([ac06ee0](https://github.com/laft-linux/laft/commit/ac06ee0e7c6c39225a2043255ad529a491c5daee))

### 🚜 Refactor

- *(boot)* Parse device names with the parser in laft-core - ([b12cfe1](https://github.com/laft-linux/laft/commit/b12cfe117d7ee041be106ff74b518feceea64568))
- *(core)* Share RFC 3339 timestamps - ([dee21fd](https://github.com/laft-linux/laft/commit/dee21fd101b8afa20fe9ba49765365d8426dc6e3))

### 📚 Documentation

- *(core)* Say which trigger changes bump the table version - ([07e75f7](https://github.com/laft-linux/laft/commit/07e75f7dc3c761b593aee8532dfa8c5934e5ac3b))

### 🧪 Testing

- *(core)* Cover the text serde of PkgRef and Sha256Hash - ([6f7d5de](https://github.com/laft-linux/laft/commit/6f7d5deb0af2e6f7466952e7205228c4bc73640d))
- *(core)* Cover <= and > constraints with revisions - ([08c4cf1](https://github.com/laft-linux/laft/commit/08c4cf1c2e2081ac59f09f1fcf1ca9ebe2804b25))

### ⚙️ Miscellaneous Tasks

- Bootstrap cargo workspace - ([f4423d7](https://github.com/laft-linux/laft/commit/f4423d7c63b7878b98e91c4d51617825a9934f68))

### Build

- Declare dependencies once in the workspace - ([c57dc30](https://github.com/laft-linux/laft/commit/c57dc30940b71ce4f9b6baaecd4eb24a1ae2a030))
