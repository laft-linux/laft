//! The command line of `laft-build`.

use std::path::PathBuf;

use clap::{Args, Parser, Subcommand};

/// Builds Laft packages from recipes.
#[derive(Debug, Parser)]
#[command(name = "laft-build", version)]
pub(crate) struct Cli {
    /// The build root. Defaults to `$LAFT_BUILD_ROOT`, then to
    /// `$XDG_DATA_HOME/laft-build` or `~/.local/share/laft-build`.
    #[arg(long, value_name = "DIR")]
    pub(crate) root: Option<PathBuf>,
    /// A recipe repository, lowest priority first. Repeat for overlays.
    /// With NAME=DIR, use NAME and the supplied merge order.
    /// Defaults to the colon separated list in `$LAFT_RECIPES`. The
    /// `stage` command takes its repository from the stage file instead.
    #[arg(long = "recipes", value_name = "[NAME=]DIR")]
    pub(crate) recipes: Vec<PathBuf>,
    /// Print machine readable JSON on standard output.
    #[arg(long)]
    pub(crate) json: bool,
    /// Set an option of a recipe: `--set mesa.llvm=false`. Repeat for
    /// more. A package that declares no such option, or an option whose
    /// tag does not exist, is refused.
    #[arg(long = "set", value_name = "PKG.OPTION=VALUE")]
    pub(crate) set: Vec<String>,
    /// Fix an option of the views a build resolves: `--option
    /// mesa.llvm=false`. Repeat for more. Unlike `--set`, this changes no
    /// recipe evaluation, and the package may be one that no recipe of
    /// this repository defines.
    #[arg(long = "option", value_name = "PKG.OPTION=VALUE")]
    pub(crate) option: Vec<String>,
    /// Prefer an option value in the views a build resolves: `--prefer
    /// mesa.llvm=false`. Repeat for more. Unlike a fixed value, a
    /// preference does not refuse a candidate that records another value.
    #[arg(long = "prefer", value_name = "PKG.OPTION=VALUE")]
    pub(crate) prefer: Vec<String>,
    /// The option values the dependencies of a build resolve with:
    /// `context`, those of the view the package is built for (the
    /// default), or `defaults`, the declared defaults of the recipes.
    #[arg(
        long = "dep-options",
        value_name = "CONTEXT|DEFAULTS",
        default_value = "context"
    )]
    pub(crate) dep_options: DepOptionsArg,
    /// What to do.
    #[command(subcommand)]
    pub(crate) command: Command,
}

/// The `--dep-options` choices.
#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub(crate) enum DepOptionsArg {
    /// The values of the view the package is built for.
    Context,
    /// The declared defaults of the recipes.
    Defaults,
}

/// The commands.
#[derive(Debug, Subcommand)]
pub(crate) enum Command {
    /// Print the evaluated recipe of a package, with its rendered phase
    /// scripts and environment.
    Eval {
        /// The package, optionally with `:variant`. Without a variant,
        /// every variant it builds is printed.
        package: String,
    },
    /// Show what would be built, in order, with the trigger codes.
    Plan {
        /// The packages. Without any, every package of the repositories.
        packages: Vec<String>,
        /// Options shared with `build`.
        #[command(flatten)]
        planning: Planning,
    },
    /// Build packages, then everything the changes make stale.
    Build {
        /// The packages, each optionally with `:variant`.
        #[arg(required = true)]
        packages: Vec<String>,
        /// Options shared with `plan`.
        #[command(flatten)]
        planning: Planning,
        /// Options of builds.
        #[command(flatten)]
        options: BuildOptions,
        /// Keep the working tree of every build.
        #[arg(long)]
        keep_work: bool,
        /// Open a shell in the sandbox of a build that fails.
        #[arg(long)]
        shell_on_failure: bool,
    },
    /// Fetch and verify the sources of packages.
    Fetch {
        /// The packages.
        #[arg(required = true)]
        packages: Vec<String>,
        /// Extra source mirrors, tried after the repositories' own.
        #[arg(long = "mirror", value_name = "URL")]
        mirrors: Vec<String>,
    },
    /// Run the phases of a build up to one phase, then open a shell in its
    /// sandbox.
    Shell {
        /// The package, optionally with `:variant`.
        package: String,
        /// The last phase to run, for example `configure`. Without it, the
        /// shell opens before the first phase.
        #[arg(long, value_name = "PHASE")]
        after: Option<String>,
        /// Options of builds.
        #[command(flatten)]
        options: BuildOptions,
    },
    /// Rebuild the latest builds of packages elsewhere, with half the jobs,
    /// in the build view of the first build and without check phases, and
    /// compare the store ids of their outputs and their package files byte
    /// for byte. Every package is checked even when an earlier one differs
    /// or fails to rebuild.
    CheckRepro {
        /// The packages, each optionally with `:variant`. Without any,
        /// every package of the repositories that has a successful build.
        packages: Vec<String>,
    },
    /// Type check and evaluate recipes and run the recipe checks.
    Lint {
        /// The packages. Without any, every package of the repositories.
        packages: Vec<String>,
    },
    /// Build packages in the given order without sandbox or build-side
    /// store, with the tools of a bootstrap system. The result is not
    /// hermetic and must never be published.
    Bootstrap {
        /// The root of the bootstrap system, whose `usr/bin` provides the
        /// tools. Inside a chroot of that system, this is `/`. The build
        /// root is the global `--root`.
        #[arg(long, value_name = "DIR")]
        target: PathBuf,
        /// Install every build straight into this directory, a system
        /// under construction, instead of making packages. A package is up
        /// to date when its build key matches the one installed there.
        #[arg(long, value_name = "DIR", conflicts_with = "unpack")]
        install: Option<PathBuf>,
        /// Make packages as usual, then unpack all but the debug info into
        /// this directory, a system under construction, so that later
        /// builds there use them. A package is up to date when its build
        /// key matches the one unpacked there. Any other package is built
        /// again, even when an earlier run made it but failed to unpack it.
        #[arg(long, value_name = "DIR")]
        unpack: Option<PathBuf>,
        /// A directory to search for programs before the target's
        /// `usr/bin`, such as the `bin` directory of a cross toolchain that
        /// the bootstrap builds. Repeat for more, searched in order.
        #[arg(long = "path", value_name = "DIR")]
        search: Vec<PathBuf>,
        /// Print what is up to date and what would be built, without
        /// building.
        #[arg(long)]
        dry_run: bool,
        /// Options of builds.
        #[command(flatten)]
        options: BuildOptions,
        /// The packages, in build order.
        #[arg(required = true)]
        packages: Vec<String>,
    },
    /// Run a bootstrap stage: build the packages of a stage file into a
    /// root, on the host or inside the root entered as a chroot, or into
    /// the build-side store, and run its scripts, in order. Finished steps
    /// and the finished packages of a step are skipped, so a failed run
    /// continues with the package or script that failed. A step that
    /// changed runs again, and so does every step after it.
    Stage {
        /// The stage file.
        file: PathBuf,
        /// The root the stage builds, its target. It gets Laft's top-level
        /// layout. A stage that installs into the store has none, and every
        /// other stage needs one. The build root is the global `--root`.
        #[arg(long, value_name = "DIR")]
        target: Option<PathBuf>,
        /// The available memory, in GiB, that a build of a recipe whose CI
        /// runner is `big` waits for, at most 1048576.
        #[arg(
            long,
            value_name = "GIB",
            default_value_t = 6,
            value_parser = clap::value_parser!(u64).range(..=1 << 20)
        )]
        min_free_gib: u64,
        /// Print what is up to date and what would run, without running.
        #[arg(long)]
        dry_run: bool,
        /// Run every step, even the finished ones.
        #[arg(long)]
        rebuild: bool,
        /// Options of builds.
        #[command(flatten)]
        options: BuildOptions,
    },
    /// Add package files that another build root made, such as the
    /// packages of a bootstrap, to the build-side store as seeds. A seed
    /// serves build views until a build here adds a package of the same
    /// origin and variant.
    Seed {
        /// The package files.
        #[arg(required = true)]
        files: Vec<PathBuf>,
    },
    /// Print the host interface `laft/recipe`, `laft/recipe-repo` or
    /// `laft/stage`, from which `stav check` and editors check recipes,
    /// repository descriptors and stage files.
    Interface {
        /// The interface to print.
        #[arg(required_unless_present = "install", value_name = "NAME")]
        name: Option<String>,
        /// Install every interface into `$XDG_DATA_HOME/stav/hosts/`, or
        /// `~/.local/share/stav/hosts/`, instead of printing one.
        #[arg(long, conflicts_with = "name")]
        install: bool,
    },
    /// List the packages whose store ids differ between two build roots.
    Compare {
        /// The first build root.
        #[arg(value_name = "DIR")]
        first: PathBuf,
        /// The second build root.
        #[arg(value_name = "DIR")]
        second: PathBuf,
    },
    /// Remove working trees, staging files and old sources.
    Gc {
        /// Also remove cached sources not used for this many days, at
        /// most 36500.
        #[arg(long, value_name = "DAYS", value_parser = clap::value_parser!(u64).range(..=36500))]
        sources_older_than: Option<u64>,
    },
}

/// How a run is planned.
#[derive(Debug, Args)]
pub(crate) struct Planning {
    /// A per-invocation resident store policy supplied by the build runner.
    #[arg(long, hide = true, value_name = "FILE")]
    pub(crate) store_admission: Option<PathBuf>,
    /// Option declarations for replaced dependency targets supplied by the build runner.
    #[arg(long, hide = true, value_name = "FILE")]
    pub(crate) dependency_options: Option<PathBuf>,
    /// Content evidence for captured named roots supplied by the build runner.
    #[arg(long = "overlay-identity", hide = true, value_name = "NAME=JSON")]
    pub(crate) overlay_identities: Vec<String>,
    /// Build the named packages even when they are up to date.
    #[arg(long)]
    pub(crate) rebuild: bool,
    /// Let the dependents of this package use its published package instead
    /// of waiting for its build, which breaks a cycle.
    #[arg(long = "use-published", value_name = "PKG")]
    pub(crate) use_published: Vec<String>,
}

/// How builds run.
#[derive(Debug, Args)]
pub(crate) struct BuildOptions {
    /// Skip check phases.
    #[arg(long)]
    pub(crate) no_check: bool,
    /// The number of parallel jobs inside a build. Defaults to the number
    /// of CPUs.
    #[arg(long, value_name = "N", value_parser = clap::value_parser!(u32).range(1..))]
    pub(crate) jobs: Option<u32>,
    /// The number of builds of one run that may run at once. Zero picks
    /// an eighth of the jobs, at least one.
    #[arg(long, value_name = "N", value_parser = clap::value_parser!(u64).range(0..))]
    pub(crate) workers: Option<u64>,
    /// The longest one phase may run, in hours, from 1 to 8760.
    #[arg(
        long,
        value_name = "HOURS",
        default_value_t = 6,
        value_parser = clap::value_parser!(u64).range(1..=8760)
    )]
    pub(crate) timeout_hours: u64,
    /// Extra source mirrors, tried after the repositories' own.
    #[arg(long = "mirror", value_name = "URL")]
    pub(crate) mirrors: Vec<String>,
}
