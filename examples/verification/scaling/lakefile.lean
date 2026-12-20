import Lake
open Lake DSL

package scaling

require stc from "../../../lean"

lean_lib Generated where
  srcDir := "../../../target/stc/lean"
  globs := #[Glob.submodules `Generated]

@[default_target]
lean_lib Scaling where
  roots := #[`Specification]

-- Optional compiler agreement proof. The default builds only Specification.
lean_lib CompilerVerification where
  roots := #[`Agreement]
