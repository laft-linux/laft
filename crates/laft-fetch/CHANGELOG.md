
## [0.1.0] - 2026-12-15

### ⛰️  Features

- *(fetch)* Read the accepted index from the cache without syncing - ([7821819](https://github.com/laft-linux/laft/commit/7821819f66a5a7eb26c529711b75e5d0881e1591))
- *(fetch)* Download single files such as upstream source archives - ([85173b8](https://github.com/laft-linux/laft/commit/85173b8a5fc78584906317feb58c195b5d73e6f2))
- *(fetch)* Sync a repository channel with a cached fallback - ([e9c92af](https://github.com/laft-linux/laft/commit/e9c92afc104f5551213d02d3e4f6f30a739fee65))
- *(fetch)* Add the repository transport and package cache - ([9779f9e](https://github.com/laft-linux/laft/commit/9779f9ed95c092ece42902434e80e62ce8348fb8))
- *(index)* [**breaking**] Carry the profile in comments and records - ([d3d1448](https://github.com/laft-linux/laft/commit/d3d144827b523b0839d7f2e2c49df0402b1da375))
- *(index)* [**breaking**] Record options, recipes and profile members - ([b27017c](https://github.com/laft-linux/laft/commit/b27017c3b641f45d54ba9ce8c73ded92c5f763d4))
- Package options in recipes, metadata and build keys - ([88fbc39](https://github.com/laft-linux/laft/commit/88fbc3920a0717c058904dc7820a1acc5cef3e69))

### 🐛 Bug Fixes

- *(fetch)* Report a cached index revocation even if removal fails - ([8a42349](https://github.com/laft-linux/laft/commit/8a4234950407c2d0141704161a703e0d0b6ffb3e))
- *(fetch)* Harden resumes, keys.json lookup and the index cache - ([a8b61a6](https://github.com/laft-linux/laft/commit/a8b61a6a565c6556620fe8b3e08a41ae5add6994))
- *(laft-fetch)* Accept the colon of a hash in paths - ([d5a61da](https://github.com/laft-linux/laft/commit/d5a61dadc8bee187d9972f1a9cc5b0b7dc56b5a4))
- *(laft-fetch)* Fetch a repository profile index - ([d823d40](https://github.com/laft-linux/laft/commit/d823d402c966b819045e2362cfb5402de07b3ab6))

### 📚 Documentation

- *(fetch)* Say which download errors name a file - ([5800c10](https://github.com/laft-linux/laft/commit/5800c10ec0811dbac1220925bd8c0e303d63eab3))

### 🧪 Testing

- *(fetch)* Cover a corrupt state record and a cut-off transfer - ([ff81c14](https://github.com/laft-linux/laft/commit/ff81c14a434b5b9d510b6101fb203db45c17abd5))
- Remove read-only test trees through a shared helper - ([747454a](https://github.com/laft-linux/laft/commit/747454a427b3207581b79e93b53904710ab58253))
