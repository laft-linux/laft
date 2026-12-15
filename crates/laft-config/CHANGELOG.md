
## [0.1.0] - 2026-12-15

### ⛰️  Features

- *(activate)* Render filesystems and swap into /etc/fstab - ([d41a822](https://github.com/laft-linux/laft/commit/d41a82221d3510d619435d90b20bcca6d017608c))
- *(config)* Discover repositories before typing package options - ([491b513](https://github.com/laft-linux/laft/commit/491b51390316a9c557e8c8f4825f6a3ea5b5c097))
- *(config)* Refuse an overlay named like a repository - ([f4f1e35](https://github.com/laft-linux/laft/commit/f4f1e359274b6b134adbdbc6014eae045c9ea331))
- *(config)* Require overlays to extend enabled repositories - ([cc7d568](https://github.com/laft-linux/laft/commit/cc7d5689ee52b6414efdc20f9d66cf9ebc8d4607))
- *(config)* Check the URL and key of URL overlays - ([a02ba20](https://github.com/laft-linux/laft/commit/a02ba20c3e44047a3c770acf7d1102dd735267a8))
- *(config)* Require overlay names to be package names - ([1056f10](https://github.com/laft-linux/laft/commit/1056f101ae3e411fd9004b2e1572bf26769e1bf0))
- *(config)* Reject a key on a path overlay - ([590df2c](https://github.com/laft-linux/laft/commit/590df2ca9334aadf4939a3f7dec5224e6f83b206))
- *(config)* Check the permissions of path overlay files - ([0bd8889](https://github.com/laft-linux/laft/commit/0bd888970433ae8e8aa2d18144cd18593f40884e))
- *(config)* Check the recipe repository of path overlays - ([a826547](https://github.com/laft-linux/laft/commit/a826547f9ab2a36ce0d12d49f9249445af022812))
- *(config)* Require one source per overlay - ([937a7e3](https://github.com/laft-linux/laft/commit/937a7e3dd35705158fc09145979bf5f4d0f9d258))
- *(config)* Add overlay blocks to the system schema - ([964ef1f](https://github.com/laft-linux/laft/commit/964ef1f10dad0dec2dad3c9ec02808c73ebe7f76))
- *(config)* Follow one profile of a channel per repository - ([f5e0945](https://github.com/laft-linux/laft/commit/f5e0945371538c4a864e7ed094c4da0f8360af29))
- *(config)* Note the options the module leaves out - ([5115146](https://github.com/laft-linux/laft/commit/5115146742bf51211617d3b90f569f43380053de))
- *(config)* Derive the option values each view resolves with - ([e74ae48](https://github.com/laft-linux/laft/commit/e74ae481db40acb9e2274a8a064b09cce07d13ac))
- *(config)* Add the build block for local builds - ([9d91b9a](https://github.com/laft-linux/laft/commit/9d91b9ac7d563aeb379687a590d7d85ec2e798ad))
- *(config)* Render the package options module - ([2d109bf](https://github.com/laft-linux/laft/commit/2d109bfbce41030286c3176a8cfced08a5134797))
- *(config)* Record the evaluated value and files, and evaluate alone - ([a1b7f28](https://github.com/laft-linux/laft/commit/a1b7f28d6c1eaaf0086d617a46a77520b68bc85a))
- *(config)* Accept the fstab forms for swap devices - ([4c18639](https://github.com/laft-linux/laft/commit/4c186396bb9358f29359593700bad1a865a5f3ea))
- *(config)* Adopt plain package references and finer spans - ([0dabe7a](https://github.com/laft-linux/laft/commit/0dabe7a6cbb35d3a696fbaa91c30098081041c4a))
- *(config)* Evaluate and validate the system configuration - ([2416a34](https://github.com/laft-linux/laft/commit/2416a34d97642d430bb129c4d96c44c84b0210d2))
- *(core)* Expose the static account names - ([8873743](https://github.com/laft-linux/laft/commit/887374382c12f5a2e42e8abea4a9a439bcebc8f9))
- *(laft)* Resolve views with option values and buildables - ([0019477](https://github.com/laft-linux/laft/commit/0019477c1357cf5c4f68c20bb661cb11d29a7763))
- *(resolve)* Explain option values that moved off preferred - ([3e17ec2](https://github.com/laft-linux/laft/commit/3e17ec296d801136d9ac6c2ead6d6d701fc07b3d))
- Describe Laft's Stav hosts as host interfaces - ([ed552f8](https://github.com/laft-linux/laft/commit/ed552f8aa5ad9b95223c3e70e574a880e0a0c6fd))
- Option constraints in the dependency grammar - ([3a40e45](https://github.com/laft-linux/laft/commit/3a40e450fa7824d3aee3dcbdd0d356971fd9749f))

### 🐛 Bug Fixes

- *(activate)* Require root in immutable account sets - ([820b730](https://github.com/laft-linux/laft/commit/820b730740801d52ee70f9773d9c9a2e31c2a83b))
- *(activate)* Reconcile services in the initial mount namespace - ([e8fee46](https://github.com/laft-linux/laft/commit/e8fee46393d3592600880ade78109d935b274f7b))
- *(build)* Explain conservative provenance results - ([c44a48f](https://github.com/laft-linux/laft/commit/c44a48f212911501f729432b16946951a6e20d93))
- *(config)* Recognize named-view overlay outputs - ([a1e6749](https://github.com/laft-linux/laft/commit/a1e6749c43b23bf3c2bdc55d51b4be4bbfa27125))
- *(config)* Validate references against merged recipe outputs - ([e7e02f8](https://github.com/laft-linux/laft/commit/e7e02f86d15aa32e547ab2b637592ae690254749))
- *(config)* Report every error of an overlay with a bad name - ([74dc7af](https://github.com/laft-linux/laft/commit/74dc7afd3e2d882894e5362ec2b1412e9092c130))
- *(config)* Name the overlay entry that cannot be checked - ([f149ff8](https://github.com/laft-linux/laft/commit/f149ff82707a2aeb52c942dfbdede191bab317b7))
- *(config)* Preserve literal behavior and trust diagnostics - ([6494ef5](https://github.com/laft-linux/laft/commit/6494ef505f5f2b2a33211f27abdd48ef5706d88e))
- *(config)* Redact secrets from generation records - ([5f688ce](https://github.com/laft-linux/laft/commit/5f688cef9d24945d92a9e7b076042a12275c53ec))
- *(config)* Enforce root-only configuration writers - ([58da91c](https://github.com/laft-linux/laft/commit/58da91c089a311e90c578541d4825cf927c07a05))
- *(config)* Check a profile name with the index rule - ([640bcc3](https://github.com/laft-linux/laft/commit/640bcc38f39bd0dd6d5e6748dc86a9cdc3e74bd5))
- *(config)* Resolve every view from the system values - ([998092a](https://github.com/laft-linux/laft/commit/998092a456a2d52fbdb8f2ad8f5d4058600da56b))
- *(config)* Reserve the options struct name first - ([bf915ee](https://github.com/laft-linux/laft/commit/bf915ee08508224fbb6fcaa3947b40e8558a6962))
- *(config)* Scope the DHCP loopback helper - ([6676b45](https://github.com/laft-linux/laft/commit/6676b453a33348e9daa70c1c159f837a9b137d0a))
- *(config)* Prepare DHCP and SSH services for boot - ([0a0c9d7](https://github.com/laft-linux/laft/commit/0a0c9d790e91a40e2e7ba14400365be24f287469))
- *(config)* Give the clock service a state directory - ([10c694d](https://github.com/laft-linux/laft/commit/10c694d420a36c6a30a7d3034c19baad4bb49bf5))
- *(config)* Point getty dependency errors at the disabled service - ([9a42b22](https://github.com/laft-linux/laft/commit/9a42b2296b526c3e416d3687bc3b673454376d8c))
- *(config)* Reserve the initrd view name - ([6c2ebac](https://github.com/laft-linux/laft/commit/6c2ebac48fac4af9f25c80b67148d8bdc9581bfa))
- *(config)* Fail instead of recording an empty configuration - ([e434061](https://github.com/laft-linux/laft/commit/e43406125344814f31dd8fc4ad7bd6b983625b91))
- *(config)* Skip the early warning when the base sets it - ([3f6bfd5](https://github.com/laft-linux/laft/commit/3f6bfd53bb6a6142d74735bfbac9e78b1f3d2e73))
- *(config)* Give exhausted ids and unknown accounts their own codes - ([1052de8](https://github.com/laft-linux/laft/commit/1052de8bf6df8bac214aff04b2ce18b566fe6b66))
- *(config)* Locate spans that start inside a character - ([7bbddbb](https://github.com/laft-linux/laft/commit/7bbddbb7d9b1ea95367ec1e01b01e7e6322e0029))
- *(config)* Point value errors at the setting they are about - ([2dd2357](https://github.com/laft-linux/laft/commit/2dd235706ffec994c39e273cff0d3da7123f438f))
- *(config)* Refuse /etc mounts and accept ext2 and ext3 roots - ([850ff8c](https://github.com/laft-linux/laft/commit/850ff8c5d4e69c484c2f5ae2dd1f323e9a98e6f4))
- *(config)* Check every device that laft-boot parses - ([9167cfa](https://github.com/laft-linux/laft/commit/9167cfa4edb91713531da8c2998e8f6b2e68015a))
- *(core)* Add the laft-build account to the static registry - ([30c4aff](https://github.com/laft-linux/laft/commit/30c4aff96f0361d6665fc7c610f3b271132a50b5))
- *(laft)* Recover a load from a stale option cache - ([12f5eac](https://github.com/laft-linux/laft/commit/12f5eac0503ef8543f988a4c54a722098614d843))
- *(laft)* List options from the schema and stop at references - ([fde1510](https://github.com/laft-linux/laft/commit/fde15103bb3a7f77c3215b6af347586c7e3aa46d))
- *(svc)* Order gettys after turnstiled only when it is enabled - ([385b662](https://github.com/laft-linux/laft/commit/385b662cee652f8a62539c05cbca6fd1efba7fe8))

### 🚜 Refactor

- *(config)* Drop the unused Spdx symbol type - ([c108d49](https://github.com/laft-linux/laft/commit/c108d494204ed820d9a216e5d040ef765918a9c6))
- *(svc)* Declare the standard services only in base.stav - ([9c41116](https://github.com/laft-linux/laft/commit/9c41116ea8102f995a28fabe9b47c4a8d3c5e83b))
- Stop dropping check failures and a dead fallback - ([afe875f](https://github.com/laft-linux/laft/commit/afe875f4b5dfc0d801061a28c2d4c3206ad6682b))

### 📚 Documentation

- *(config)* Call the desktop catalog entries parts - ([59775dc](https://github.com/laft-linux/laft/commit/59775dc9c55efb41e83bb05ecd5a77500a224d95))
- *(config)* Say the recipe reader sees only trusted overlays - ([e3c7c9b](https://github.com/laft-linux/laft/commit/e3c7c9b908e1b8528dd8e3e6ffe4e584c7dd55b7))
- *(config)* Say how build fields meet the flags - ([1828c69](https://github.com/laft-linux/laft/commit/1828c69f094aeb9eb447d1f11202ab32a7eda530))
- *(config)* Name the generated option types - ([72b85d9](https://github.com/laft-linux/laft/commit/72b85d9a8c68e6afa336009100e500af4c34b63f))

### 🧪 Testing

- *(config)* Cover disabled overlay URLs and the C1703 code - ([52b93c7](https://github.com/laft-linux/laft/commit/52b93c724f431ca5bcac5e0e97e01655f355d6c1))
- *(config)* Check that a refused overlay is never read - ([573f852](https://github.com/laft-linux/laft/commit/573f8529a3df8ed1477651e4a95a38ca66bf0826))
- *(config)* Cover option values - ([df8aced](https://github.com/laft-linux/laft/commit/df8aced0e06b42595e9ad6c81fd3e10499ba6881))

### Build

- *(deps)* Upgrade Stav to 0.4.0 - ([6726588](https://github.com/laft-linux/laft/commit/67265886da1a07079b687c57c0efea52733885eb))
- Depend on the sibling Stav checkout by path - ([8387955](https://github.com/laft-linux/laft/commit/83879555d3125953867f986ce6b02b18d00a757f))
