
## [0.1.0] - 2026-12-15

### ⛰️  Features

- *(build)* [**breaking**] Record captured overlay provenance - ([bd01a50](https://github.com/laft-linux/laft/commit/bd01a50d249052d089b11fe4bf9f4af5c22bdad3))
- *(build)* [**breaking**] Write buildinfo format 3 with the recipe inputs - ([b4f12bb](https://github.com/laft-linux/laft/commit/b4f12bb3347b882cbe34b1042838ebfbc8679d4c))
- *(build)* [**breaking**] Record recipe repository provenance - ([4e1fa15](https://github.com/laft-linux/laft/commit/4e1fa155c019b1b0baa5b366ce6b19823c7da340))
- *(index)* Let one revision hold two option sets - ([bccfa3b](https://github.com/laft-linux/laft/commit/bccfa3bba7b103a8f30d89d94d20338532d77a22))
- *(index)* [**breaking**] Carry the profile in comments and records - ([d3d1448](https://github.com/laft-linux/laft/commit/d3d144827b523b0839d7f2e2c49df0402b1da375))
- *(index)* [**breaking**] Record options, recipes and profile members - ([b27017c](https://github.com/laft-linux/laft/commit/b27017c3b641f45d54ba9ce8c73ded92c5f763d4))
- *(recipes)* Give each publish set a name of its own - ([61ef519](https://github.com/laft-linux/laft/commit/61ef519d22e5d7ab27e493c57d8df28c991a2691))
- *(repo)* Publish overlay snapshots that extend a base - ([e37620d](https://github.com/laft-linux/laft/commit/e37620d5eb050a787d8fccfb9f66c0b13809a4a1))
- *(repo)* Renew signed channel and profile indexes - ([542b7cf](https://github.com/laft-linux/laft/commit/542b7cf7905c88f4111927a759889e44e1a2d9b8))
- *(repo)* Check the profile promise, snapshots and revisions - ([76b3435](https://github.com/laft-linux/laft/commit/76b34357e53ff66ec8d632bb31c66719dd66db98))
- *(repo)* Add the option checks KR012 to KR015 - ([5141a59](https://github.com/laft-linux/laft/commit/5141a59c76a50f1238be7e297fcaab7ebd348fc5))
- *(repo)* Record the recipe snapshot and option declarations - ([b5578da](https://github.com/laft-linux/laft/commit/b5578da291fdb17379903d82ccc9333e4dc40244))
- *(repo)* Give a channel a profile dimension - ([6277acb](https://github.com/laft-linux/laft/commit/6277acb1af84493b2a840a58b3320a6732d7d171))
- *(repo)* Add laft-repo to index, check, sign and publish repos - ([075e423](https://github.com/laft-linux/laft/commit/075e4232ee583138af9c1738c08d72592dc933f7))
- Option constraints in the dependency grammar - ([3a40e45](https://github.com/laft-linux/laft/commit/3a40e450fa7824d3aee3dcbdd0d356971fd9749f))
- Package options in recipes, metadata and build keys - ([88fbc39](https://github.com/laft-linux/laft/commit/88fbc3920a0717c058904dc7820a1acc5cef3e69))
- Rank alternatives by the priority their recipe gives - ([ed4f1c3](https://github.com/laft-linux/laft/commit/ed4f1c3dd198eaf3f73863b650f376d49b9ea1b9))

### 🐛 Bug Fixes

- *(build)* Leave unverifiable option constraints to resolution - ([c7f4e5b](https://github.com/laft-linux/laft/commit/c7f4e5be2470f5fa142a94033423e6e3a8825dcc))
- *(index)* Sort entries by the order the format validates - ([8a3c261](https://github.com/laft-linux/laft/commit/8a3c2612518f3ab5da92cbc43aec1b4140595966))
- *(repo)* Say when a base snapshot differs from its index - ([8a697e2](https://github.com/laft-linux/laft/commit/8a697e22128e34bc268d968085adda2bbd3e5873))
- *(repo)* Merge overlay recipes into their base snapshots - ([3fffee1](https://github.com/laft-linux/laft/commit/3fffee1c6e3dfa59ce761423c50a56498e55c506))
- *(repo)* Replace legacy buildinfo with clean evidence - ([1439fbd](https://github.com/laft-linux/laft/commit/1439fbdbbe9267792cac85c13d7bde3cc80286ed))
- *(repo)* Retain renewal warnings across publication errors - ([7dce0e6](https://github.com/laft-linux/laft/commit/7dce0e625c6f6587a4c55edce660e6f7b7ce5bd9))
- *(repo)* Harden renewal cleanup and number preservation - ([33a1abf](https://github.com/laft-linux/laft/commit/33a1abf0b0403e88fc5f3b080c21cfef851d0a21))
- *(repo)* The revision identity compares architectures - ([69c0be2](https://github.com/laft-linux/laft/commit/69c0be26f8530f706b55b51b300ed07f20d635e1))
- *(repo)* Report every option set that ships generated files - ([8ef0224](https://github.com/laft-linux/laft/commit/8ef0224eb7c0e5325682385e49e4e8dbd3b32825))
- *(repo)* Index refuses pool bytes other than the build - ([4b44252](https://github.com/laft-linux/laft/commit/4b442527564b04b2b53fba057c151120f89a5e46))
- *(repo)* KR012 passes over options the cap never set - ([15ef8c7](https://github.com/laft-linux/laft/commit/15ef8c7de0754c77aaaae8248bf62190e166cba9))
- *(repo)* The yank guard compares option values - ([32fb813](https://github.com/laft-linux/laft/commit/32fb8138addddce8f99f6cb2b7d392f317eb8951))
- *(repo)* Report a single option without effect - ([2abcb01](https://github.com/laft-linux/laft/commit/2abcb0134b2d357d3a432f087bff42115a8cd929))
- *(repo)* Exempt profile indexes from the store id rule - ([0a463ec](https://github.com/laft-linux/laft/commit/0a463ec4dd9b798af7b593c40666ba9bcec49c49))
- *(repo)* KR015 reads option declarations from base indexes - ([86e9059](https://github.com/laft-linux/laft/commit/86e90598761c12fbb1f0b32087180066d0c251d6))
- *(repo)* Index describes its own generation alone - ([8cbb69e](https://github.com/laft-linux/laft/commit/8cbb69e5c039890f2e9d6fd3ff07cfee26b6aa65))
- *(repo)* Promote the option members of the source channel - ([bf6751a](https://github.com/laft-linux/laft/commit/bf6751af4d5d55bbad08f877e15821dba95102d4))
- *(repo)* Check option metadata by recipe origin - ([0422e86](https://github.com/laft-linux/laft/commit/0422e867557d42399ee9ef26700b9c856ef1e69d))
- *(repo)* Note the option combinations KR012 skips - ([c178758](https://github.com/laft-linux/laft/commit/c178758a8bf8befcc9ce96e6e0043638cbf99546))
- *(repo)* Make recipe snapshots durable and documented - ([33b1e0c](https://github.com/laft-linux/laft/commit/33b1e0c6be2ac85e0d09af38646fb95853d2ce2e))
- *(repo)* Sweep option value combinations in KR012 - ([e806cb2](https://github.com/laft-linux/laft/commit/e806cb20c6f77b2691ef0ea67da694f476895e2d))
- *(repo)* Drop the stale option declarations of a package - ([f62f5e3](https://github.com/laft-linux/laft/commit/f62f5e3ff80c09501fc4bf120f27772cdb606a1c))
- *(repo)* Compare option values in the revision check - ([39a2613](https://github.com/laft-linux/laft/commit/39a26135de02f9c8e4a7ddd6652d708c8ec26558))
- *(repo)* Accept alternatives groups with a single top priority - ([b2f596f](https://github.com/laft-linux/laft/commit/b2f596ff229e334d4b84c8798a10e1bdec83f02d))
- *(repo)* Verify the soak source and refuse unlisted signing keys - ([3995046](https://github.com/laft-linux/laft/commit/3995046a0dca08be995bb18460a5b91fab9fa3de))
- *(repo)* Stop publishing mirrors.json until a client reads it - ([8f52f8e](https://github.com/laft-linux/laft/commit/8f52f8e682ce5884704480c5a6deaddf073524a6))
- *(repo)* Tighten KR007, buildinfo, yank and keys signature checks - ([7f95adb](https://github.com/laft-linux/laft/commit/7f95adbeefa27e0d7d074f34351e9a22398e1a53))
- *(resolve)* The local repository wins only on the same identity - ([181d24f](https://github.com/laft-linux/laft/commit/181d24f4b156c2fd0b6a460699f983977209ab5a))

### 🚜 Refactor

- *(repo)* Ask laft-build which bases have a recipe - ([f76b930](https://github.com/laft-linux/laft/commit/f76b93009026c11b3c1f913403cbb727cabba28a))

### 📚 Documentation

- *(repo)* Correct the value combinations doc - ([3f50449](https://github.com/laft-linux/laft/commit/3f50449ba961ff84c53530d0b99b22928d57525c))
- *(repo)* Describe recipe snapshots and profiles - ([0a186a7](https://github.com/laft-linux/laft/commit/0a186a71f5351f4a473f6c2b30f73e2b65fb7170))

### 🧪 Testing

- *(repo)* Publish a repository and fetch from it as a client - ([d03d754](https://github.com/laft-linux/laft/commit/d03d754ce22157d4ceea0038f6c89605838cba8c))
- Remove read-only test trees through a shared helper - ([747454a](https://github.com/laft-linux/laft/commit/747454a427b3207581b79e93b53904710ab58253))
