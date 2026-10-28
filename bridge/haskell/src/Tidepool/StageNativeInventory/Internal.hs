-- | Constructor access belongs to the pipeline, product admission and
-- certification owners. Lowering consumes the opaque public views.
module Tidepool.StageNativeInventory.Internal where

import qualified Data.Map.Strict as Map
import qualified Data.Set as Set
import qualified Data.Text as T
import GHC.Types.Name (Name)
import GHC.Unit.Module (Module)
import GHC.Unit.Module.ModSummary (ModSummary)
import Tidepool.ExecutionSchema (SymbolIdentity, CertifiedGroupFor)
import Tidepool.ExactScope
  ( ExactScope, ExactProduct, ExactOriginalGroup, CanonicalInterfaceProof
  , WorldOriginalReference )
import Tidepool.HomeProducts (CanonicalOriginalInput)
import Tidepool.ModuleCandidates (ModuleCandidate, CandidateGroup)
import Tidepool.PackageWitness (PackageImportEvidence)

data CandidateLoading = CandidateInterfaceOnly | CandidateLoadForExecution
  deriving (Eq, Show)

data AdmittedSourceCandidate = AdmittedSourceCandidate
  { admittedCandidateOriginal :: !ModuleCandidate
  , admittedCandidateRoots :: !PackageImportEvidence
  , admittedCandidateLoading :: !CandidateLoading
  , admittedCandidateProof :: !CanonicalInterfaceProof
  , admittedCandidateSummary :: !ModSummary
  }

-- These are retained issuer outputs, not claims reconstructed from symbol
-- spelling. A World reference has no group ordinal before native exchange.
data AdmittedNativeInput
  = CandidateNativeInput !AdmittedSourceCandidate !CandidateGroup
  | ExactNativeInput !ExactScope !ExactProduct !ExactOriginalGroup
  | WorldOriginalNativeInput !WorldOriginalReference
  | PriorNativeInput !CertifiedStageNativeStore

-- Issued from successful certification. Coordinates and source seals retain
-- their actual versions; World references do not acquire invented group ids.
type NativeGroupCoordinate = (T.Text,T.Text,Maybe T.Text,Word)
data CertifiedStageNativeStore = CertifiedStageNativeStore
  { certifiedNativeBinderOwners :: !(Map.Map SymbolIdentity NativeGroupCoordinate)
  , certifiedNativeGroups :: !(Map.Map NativeGroupCoordinate (CertifiedGroupFor WorldOriginalReference))
  , certifiedNativeReferences :: !(Map.Map SymbolIdentity WorldOriginalReference)
  , certifiedNativeSourceSeals :: !(Map.Map (T.Text,T.Text,Maybe T.Text) (T.Text,T.Text,T.Text))
  , certifiedNativeModuleOwners :: !(Set.Set (T.Text,T.Text))
  }

data AdmittedNativeModule
  = CandidateNativeModule !AdmittedSourceCandidate
  | ExactNativeModule !ExactScope !ExactProduct
  | WorldOriginalNativeModule !WorldOriginalReference
  | PriorNativeModule !CertifiedStageNativeStore

data StageNativeInputBasis = StageNativeInputBasis
  { inputBasisBindings :: !(Map.Map Name (SymbolIdentity, AdmittedNativeInput))
  , inputBasisImportedModules :: !(Map.Map Module AdmittedNativeModule)
  , inputBasisCanonicalSources :: !(Map.Map Module CanonicalOriginalInput)
  }

data HomeModuleProjectionScope = HomeModuleProjectionScope
  !StageNativeInputBasis !Module
