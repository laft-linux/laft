
## [0.1.0] - 2026-12-15

### ⛰️  Features

- *(config)* Render the package options module - ([2d109bf](https://github.com/laft-linux/laft/commit/2d109bfbce41030286c3176a8cfced08a5134797))
- *(index)* Keep index records under a name prefix - ([8332221](https://github.com/laft-linux/laft/commit/8332221e7706314d8db158ae08eced64ceb71ba7))
- *(index)* Let one revision hold two option sets - ([bccfa3b](https://github.com/laft-linux/laft/commit/bccfa3bba7b103a8f30d89d94d20338532d77a22))
- *(index)* [**breaking**] Carry the profile in comments and records - ([d3d1448](https://github.com/laft-linux/laft/commit/d3d144827b523b0839d7f2e2c49df0402b1da375))
- *(index)* [**breaking**] Record options, recipes and profile members - ([b27017c](https://github.com/laft-linux/laft/commit/b27017c3b641f45d54ba9ce8c73ded92c5f763d4))
- *(index)* Add signed indexes and the client trust model - ([da8e7a7](https://github.com/laft-linux/laft/commit/da8e7a7de480f5aa5a8853d9de1f87ea5e7c4986))
- Package options in recipes, metadata and build keys - ([88fbc39](https://github.com/laft-linux/laft/commit/88fbc3920a0717c058904dc7820a1acc5cef3e69))

### 🐛 Bug Fixes

- *(fetch)* Report a cached index revocation even if removal fails - ([8a42349](https://github.com/laft-linux/laft/commit/8a4234950407c2d0141704161a703e0d0b6ffb3e))
- *(fetch)* Harden resumes, keys.json lookup and the index cache - ([a8b61a6](https://github.com/laft-linux/laft/commit/a8b61a6a565c6556620fe8b3e08a41ae5add6994))
- *(index)* Sort entries by the order the format validates - ([8a3c261](https://github.com/laft-linux/laft/commit/8a3c2612518f3ab5da92cbc43aec1b4140595966))
- *(index)* Read format 1 indexes from before the options work - ([f5fafc6](https://github.com/laft-linux/laft/commit/f5fafc631464c2f4f9b8cea69cea745ce0a86c1d))
- *(index)* Gate the snapshot size and check profile values - ([f0e9d0e](https://github.com/laft-linux/laft/commit/f0e9d0e2892ac6ff5a6932b338a2684e963b2a87))
- *(index)* Reject versioned pkg-config provider defaults - ([8b37a2c](https://github.com/laft-linux/laft/commit/8b37a2cea9d32927f0841c63913db32557ec5a41))
- *(index)* Report unwritable state records instead of panicking - ([79da6be](https://github.com/laft-linux/laft/commit/79da6be5324e79434274f5637bd98a0b7ba942fc))
- *(index)* Validate yanks like packages - ([05e7c77](https://github.com/laft-linux/laft/commit/05e7c779ffef3c23b813253f58c320749a34320a))
- *(index)* Let a generation floor only lower accepted generations - ([9ee0580](https://github.com/laft-linux/laft/commit/9ee058098479f04f3944ef6c0ce84b3497f40c3a))
- *(index)* Record the root key that verified keys.json - ([283b37c](https://github.com/laft-linux/laft/commit/283b37cacf45e1fc5d42b7132674a2dd7d7434b4))
- *(laft)* Reset repository and overlay records without the config - ([d406f05](https://github.com/laft-linux/laft/commit/d406f059aeeef75ff1fd1669f9c346d09c4dcc46))
- *(laft)* Keep URL overlay indexes apart in state and cache - ([8522aea](https://github.com/laft-linux/laft/commit/8522aea69dd801b1abfca9d9f06e5a3439926612))
- *(repo)* Check option metadata by recipe origin - ([0422e86](https://github.com/laft-linux/laft/commit/0422e867557d42399ee9ef26700b9c856ef1e69d))

### 🚜 Refactor

- *(index)* Drop the unread signing time from index records - ([92b5930](https://github.com/laft-linux/laft/commit/92b59303e5b622689139623a92ab412e3615c6ba))
- *(index)* Share the serde text form macro from laft-core - ([651b4b1](https://github.com/laft-linux/laft/commit/651b4b195e65e94e94031c7b39f7a3120704afce))
- *(index)* Parse the comment architecture with Arch::from_str - ([70b4537](https://github.com/laft-linux/laft/commit/70b453780cbc903f3917ca821b4eea429c252718))

### 📚 Documentation

- *(index)* Mention the profile in the accept checks - ([abcf231](https://github.com/laft-linux/laft/commit/abcf231ebad7d2bb40ddfb982da3be768e6a7afd))

### 🧪 Testing

- *(index)* Round-trip generated indexes and keys.json files - ([148d547](https://github.com/laft-linux/laft/commit/148d54715a3c2a24bb1c34b873e2842e32a3fde3))
- Remove read-only test trees through a shared helper - ([747454a](https://github.com/laft-linux/laft/commit/747454a427b3207581b79e93b53904710ab58253))
