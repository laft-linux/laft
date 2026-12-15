
## [0.1.0] - 2026-12-15

### ⛰️  Features

- *(index)* Let one revision hold two option sets - ([bccfa3b](https://github.com/laft-linux/laft/commit/bccfa3bba7b103a8f30d89d94d20338532d77a22))
- *(index)* [**breaking**] Record options, recipes and profile members - ([b27017c](https://github.com/laft-linux/laft/commit/b27017c3b641f45d54ba9ce8c73ded92c5f763d4))
- *(resolve)* Enforce overlay ownership per view - ([2b91625](https://github.com/laft-linux/laft/commit/2b91625588038d818efbad2eb65243f4cfa7215c))
- *(resolve)* Expose the owners of a package name - ([653c4f1](https://github.com/laft-linux/laft/commit/653c4f16b27721f4dafe8787c31f9610e631d0a1))
- *(resolve)* Explain option values that moved off preferred - ([3e17ec2](https://github.com/laft-linux/laft/commit/3e17ec296d801136d9ac6c2ead6d6d701fc07b3d))
- *(resolve)* Build with the preferred values of the view - ([4cdeb8e](https://github.com/laft-linux/laft/commit/4cdeb8ece34f9c51de26df17cd3cd40842777056))
- *(resolve)* S012 for two requests needing clashing values - ([d32abb0](https://github.com/laft-linux/laft/commit/d32abb0d68346697a27e0feae759c40f8dfb52a5))
- *(resolve)* Report S012 and S013 for option conflicts - ([c18ca8c](https://github.com/laft-linux/laft/commit/c18ca8cfb7203286d36c519fe7e9f64d837fddbb))
- *(resolve)* Prefer option values by deviations then declaration - ([c01b777](https://github.com/laft-linux/laft/commit/c01b7773ecd3d07df7cda82a3eb22db6fa599bfa))
- *(resolve)* Select buildable candidates and report S011 - ([9458732](https://github.com/laft-linux/laft/commit/9458732ab295cb86ec5ce26b7efef0fd662dcd15))
- *(resolve)* Enforce option constraints in selection - ([191af24](https://github.com/laft-linux/laft/commit/191af248f9afe862ab6fa748cc46d03333cd753c))
- *(resolve)* Resolve views from repository indexes - ([6081122](https://github.com/laft-linux/laft/commit/6081122e7d885889244fdf1523779e0189de664b))
- Option constraints in the dependency grammar - ([3a40e45](https://github.com/laft-linux/laft/commit/3a40e450fa7824d3aee3dcbdd0d356971fd9749f))
- Package options in recipes, metadata and build keys - ([88fbc39](https://github.com/laft-linux/laft/commit/88fbc3920a0717c058904dc7820a1acc5cef3e69))
- Rank alternatives by the priority their recipe gives - ([ed4f1c3](https://github.com/laft-linux/laft/commit/ed4f1c3dd198eaf3f73863b650f376d49b9ea1b9))

### 🐛 Bug Fixes

- *(build)* Resolve runtime seed closure before ordering - ([915a2fd](https://github.com/laft-linux/laft/commit/915a2fd37b452c1138afc78529a007014ffae4f4))
- *(build)* Reopen the work tree after the check phase from the builder - ([9854d03](https://github.com/laft-linux/laft/commit/9854d0325cdee17e55f5e852b8fbe42404419e0b))
- *(builds)* Resolve build views by option identity and context - ([7309d83](https://github.com/laft-linux/laft/commit/7309d835a36690a064e9abfa709940db99af66ae))
- *(resolve)* Report shared libraries removed by overlays - ([5d47350](https://github.com/laft-linux/laft/commit/5d473501dfb2f74329b609bc9acf93dabed4c47b))
- *(resolve)* Rank split options by their recipe origin - ([ab7b0e4](https://github.com/laft-linux/laft/commit/ab7b0e445f8991d6691d5e33b37342822714ce29))
- *(resolve)* Refine only declared build options - ([40e81bf](https://github.com/laft-linux/laft/commit/40e81bfc1700b535977337b12012987627138153))
- *(resolve)* Distinguish followed and implicit local indexes - ([3bfc053](https://github.com/laft-linux/laft/commit/3bfc05322112798667130f301c91ace8c2d93ad2))
- *(resolve)* Meet a renamed dependency with a known replacer - ([cdf0038](https://github.com/laft-linux/laft/commit/cdf00380508d808b5ecbc59eb794ae1ebfe6fb23))
- *(resolve)* Replacement deps meet a pending build - ([b7096c9](https://github.com/laft-linux/laft/commit/b7096c900e789f830ed84438c1b06390e89fd6b1))
- *(resolve)* Keep one buildable per variant - ([1af30c0](https://github.com/laft-linux/laft/commit/1af30c04d4b19fc50d1da5c7f42ba826bed7769e))
- *(resolve)* Raise S011 for denied builds after resolution - ([720c7fb](https://github.com/laft-linux/laft/commit/720c7fb376a8558399731dd0736bdc5f2cb6825a))
- *(resolve)* Satisfy provide deps from pending builds - ([94faa41](https://github.com/laft-linux/laft/commit/94faa41b548b3d4e8ff46cdbbdf3a64ab73d3d78))
- *(resolve)* The local repository wins only on the same identity - ([181d24f](https://github.com/laft-linux/laft/commit/181d24f4b156c2fd0b6a460699f983977209ab5a))
- *(resolve)* Name the request that moved an option value - ([200d356](https://github.com/laft-linux/laft/commit/200d356ad36082492e721ffdbffbbe71450bbd08))
- *(resolve)* Blame option values only when they exclude - ([6654090](https://github.com/laft-linux/laft/commit/6654090da6df593a33cd0279f7f8afc058ca2529))
- *(resolve)* Explain option values in library and conflict errors - ([d02dc50](https://github.com/laft-linux/laft/commit/d02dc50fde296724165df54b97e5ca25c9db9b22))
- *(resolve)* Print the request origin once in S013 - ([0fc0b80](https://github.com/laft-linux/laft/commit/0fc0b806c99717115691236a92e0110431ee5d54))
- *(resolve)* Rank the installed extra candidate by options - ([f2b4615](https://github.com/laft-linux/laft/commit/f2b46150f1459c8502a8aaf77d69a9f1617a8d40))
- *(resolve)* Check option constraints when following renames - ([c31d4c4](https://github.com/laft-linux/laft/commit/c31d4c432213d35143c714ba6c98dbb6e3bf6274))
- *(resolve)* Rank equal candidates by their option values - ([b6e6dc5](https://github.com/laft-linux/laft/commit/b6e6dc5f64ac7f2c00e7403492755b042cf2757a))
- *(resolve)* Name fixed values in unsatisfiable errors - ([12da933](https://github.com/laft-linux/laft/commit/12da93303c50ee04650e97f451bf8b4e3deea064))
- *(resolve)* Report option conflicts without a chain for unselected packages - ([74ecec8](https://github.com/laft-linux/laft/commit/74ecec8b0053469ac849b9fbd530c0d1b3041bab))
- *(resolve)* Hold unverifiable dep option constraints - ([5199f06](https://github.com/laft-linux/laft/commit/5199f06670d217ff79a6fbf4dbc0d0ed3b134003))
- *(resolve)* Report the first failure when the pass budget runs out - ([770901d](https://github.com/laft-linux/laft/commit/770901d1972220b15a490d8ed542468339f61c0e))
- *(resolve)* Backtrack over conflicts to find every resolution - ([af7b76d](https://github.com/laft-linux/laft/commit/af7b76d8e7a407c551f583a586819d67d827098e))

### 🚜 Refactor

- *(resolve)* Move option ranking next to its caller - ([a3d9d45](https://github.com/laft-linux/laft/commit/a3d9d45a65004441fb893799b9b4f462ab5ac1a4))
- *(resolve)* Prefix resolver error codes with S - ([00f4316](https://github.com/laft-linux/laft/commit/00f4316daef9afc4e80e6b741b4dac99222046a5))

### 🧪 Testing

- *(resolve)* Cover options and builds in the soundness property - ([27b48ca](https://github.com/laft-linux/laft/commit/27b48ca94c3837454baae4d15dc1ed22222ef5de))
- *(resolve)* Hash test ids from canonical metadata - ([b3a85b3](https://github.com/laft-linux/laft/commit/b3a85b3def575227aea4dcaf98a46d00e4663702))
- *(resolve)* Exercise option paths in the properties - ([dbb1782](https://github.com/laft-linux/laft/commit/dbb1782df94a1764ae8aee8ed1e9b9d54efa14c2))
