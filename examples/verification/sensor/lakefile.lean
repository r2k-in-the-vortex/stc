import Lake
open Lake DSL

package sensor

require stc from "../../../lean"

lean_lib Generated where
  srcDir := "target/stc/lean"
  globs := #[Glob.submodules `Generated]

lean_lib Facts

@[default_target]
lean_lib Sensor where
  roots := #[`Specification]

-- Optional compiler agreement proof. The default builds only Specification.
lean_lib CompilerVerification where
  roots := #[`Agreement]
