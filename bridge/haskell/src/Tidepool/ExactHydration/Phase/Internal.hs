-- Constructors are private to the compiler-phase issuer and hydration owner.
module Tidepool.ExactHydration.Phase.Internal
  ( PhaseHomeAuthority(..), PhaseModuleHome(..) ) where

import Data.Map.Strict qualified as Map
import Data.Set qualified as Set
import GHC.Driver.Env (HscEnv)
import GHC.Unit.Home.ModInfo (HomeModInfo)
import GHC.Unit.Module (Module, ModuleName)

data PhaseModuleHome
  = PhaseBootHome !HomeModInfo
  | PhaseInstalledOrdinaryHome !HomeModInfo
  | PhaseAvailableOrdinaryHome !HomeModInfo

data PhaseHomeAuthority = PhaseHomeAuthority
  { phaEnvironment :: !HscEnv
  , phaModuleHomes :: !(Map.Map ModuleName PhaseModuleHome)
  , phaDirectOrdinaryImports :: !(Set.Set Module)
  }
