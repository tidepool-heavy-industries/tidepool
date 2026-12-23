-- | Constructor access belongs to the pipeline, product admission and
-- certification owners. Lowering consumes the opaque public views.
module Tidepool.StageNativeInventory.Internal where

import qualified Data.Map.Strict as Map
import qualified Data.Set as Set
import qualified Data.Text as T
import qualified Data.ByteString as BS
import Data.Word (Word32)
import GHC.Types.Name (Name)
import GHC.Unit.Module (Module)
import GHC.Unit.Module.ModSummary (ModSummary)
import Tidepool.ExecutionSchema
  ( SymbolIdentity, CertifiedGroupFor, NativeInputRow, NativeGroupKey, ModuleOwnerKey
  , Generation, Sha256Hex, ProjectedGroup, GlobalWitnessFor )
import Tidepool.ExecutionEncode (ModuleProductEncoding)
import Tidepool.FinalizedModuleArtifacts (FinalizedModuleArtifacts)
import Tidepool.Timing (ProjectionObservation)
import Tidepool.ExactScope
  ( ExactScope, ExactProduct, ExactOriginalGroup, CanonicalInterfaceProof
  , WorldOriginalReference, NativeCoverage )
import Tidepool.HomeProducts (CanonicalOriginalInput)
import Tidepool.ModuleCandidates (ModuleCandidate, CandidateGroup)
import Tidepool.NativeOriginalCensus (OriginalNativeCensus, NativeGroupObservation)
import Tidepool.PackageWitness (PackageImportEvidence)

data CandidateLoading = CandidateInterfaceOnly | CandidateLoadForExecution
  deriving (Eq, Show)

data AdmittedSourceCandidate = AdmittedSourceCandidate
  { admittedCandidateOriginal :: !ModuleCandidate
  , admittedCandidateRoots :: !PackageImportEvidence
  , admittedCandidateLoading :: !CandidateLoading
  , admittedCandidateProof :: !CanonicalInterfaceProof
  , admittedCandidateNativeCensus :: !OriginalNativeCensus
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
  , certifiedNativeGroups :: !(Map.Map NativeGroupCoordinate CertifiedNativeGroup)
  , certifiedNativeReferences :: !(Map.Map SymbolIdentity WorldOriginalReference)
  , certifiedNativeSourceSeals :: !(Map.Map (T.Text,T.Text,Maybe T.Text) (T.Text,T.Text,T.Text))
  , certifiedNativeCoverage :: !(Map.Map (T.Text,T.Text) NativeCoverage)
  }

-- Witness rows and their physical carrier are issued together by successful
-- certification. An unversioned World carrier still has its actual byte seals.
data CertifiedNativeGroup = CertifiedNativeGroup
  { certifiedNativeGroupEvidence :: !(CertifiedGroupFor WorldOriginalReference)
  , certifiedNativeGroupBacking :: !BorrowedBackingIdentity
  } deriving (Eq)

data AdmittedNativeModule
  = CandidateNativeModule !AdmittedSourceCandidate
  | ExactNativeModule !ExactScope !ExactProduct
  | WorldOriginalNativeModule !WorldOriginalReference
  | PriorNativeModule !NativeCoverage

data StageNativeInputBasis = StageNativeInputBasis
  { inputBasisBindings :: !(Map.Map Name (SymbolIdentity, AdmittedNativeInput))
  , inputBasisImportedModules :: !(Map.Map Module AdmittedNativeModule)
  , inputBasisCanonicalSources :: !(Map.Map Module CanonicalOriginalInput)
  }

data HomeModuleProjectionScope = HomeModuleProjectionScope
  !StageNativeInputBasis !Module !HomeProjection

data HomeProjection = InitialHome | ExtendHome !(Map.Map Word32 [SymbolIdentity]) deriving (Eq)

data EmittedModuleOrigin = CurrentHomeModule | RecoveredHomeModule
  deriving (Eq, Ord, Show)

-- Admission compares the inputs to version derivation. A closed World
-- support set acquires its own context only after import certification.
data EmittedVersionBasis = EmittedVersionBasis !BS.ByteString !BS.ByteString !Sha256Hex
  deriving (Eq, Ord, Show)

data EmittedModuleSeals = EmittedModuleSeals
  { emittedVersionBasis :: !(Maybe EmittedVersionBasis)
  , emittedInterfaceSeal :: !Sha256Hex
  , emittedNativeSeal :: !Sha256Hex
  , emittedPackageSeal :: !Sha256Hex
  } deriving (Eq, Ord, Show)

data BorrowedBackingIdentity = BorrowedBackingIdentity
  { borrowedGroupKey :: !NativeGroupKey
  , borrowedActualVersion :: !(Maybe Sha256Hex)
  , borrowedInterfaceSeal :: !Sha256Hex
  , borrowedNativeSeal :: !Sha256Hex
  } deriving (Eq, Ord, Show)

data AdmittedEmittedModule = AdmittedEmittedModule
  { emittedModuleOwner :: !ModuleOwnerKey
  , emittedModuleOrigin :: !EmittedModuleOrigin
  , emittedModuleEncoding :: !ModuleProductEncoding
  , emittedModuleSeals :: !EmittedModuleSeals
  , emittedModulePackageBytes :: !BS.ByteString
  , emittedModuleCanonicalProof :: !(Maybe CanonicalInterfaceProof)
  , emittedModuleObservation :: !(Maybe ProjectionObservation)
  }

data CertifiedPackageOwner = CertifiedPackageOwner
  { certifiedPackageModule :: !ModuleOwnerKey
  , certifiedPackageInterfaceSeal :: !Sha256Hex
  } deriving (Eq, Ord, Show)

data RecordedPackageEvidence
  = UnresolvedPackageDemand
  | CertifiedPackageEvidence !CertifiedPackageOwner
  deriving (Eq, Ord, Show)

data RecordedNativeInputOwner
  = HomeGroupInput !NativeGroupKey
  | WorldOriginalInput !WorldOriginalReference
  | RetainedGenerationInput !Generation
  | ExternalPackageInput !RecordedPackageEvidence
  deriving (Eq, Ord)

type RecordedNativeInput = NativeInputRow RecordedNativeInputOwner

data AdmittedHomeGroupBacking
  = EmittedHomeGroupBacking !AdmittedEmittedModule !ProjectedGroup
  | CandidateHomeGroupBacking !BorrowedBackingIdentity !AdmittedSourceCandidate !NativeGroupObservation
  | ExactHomeGroupBacking !BorrowedBackingIdentity !ExactScope !ExactProduct !ExactOriginalGroup ![GlobalWitnessFor WorldOriginalReference]
  | HistoricalHomeGroupBacking !BorrowedBackingIdentity ![GlobalWitnessFor WorldOriginalReference]
  | PriorHomeGroupBacking !CertifiedStageNativeStore !CertifiedNativeGroup

data AdmittedHomeGroup = AdmittedHomeGroup
  { admittedGroupKey :: !NativeGroupKey
  , admittedGroupBinders :: ![SymbolIdentity]
  , admittedGroupInputs :: ![RecordedNativeInput]
  , admittedGroupBacking :: !AdmittedHomeGroupBacking
  }

-- Historical edges retain their destination key. This partition describes
-- the selected namespace only; it is never used to re-resolve those edges.
data NativeBindingOwner
  = NativeHomeBinding !NativeGroupKey
  | NativeWorldBinding !WorldOriginalReference
  deriving (Eq, Ord)

data StageNativeInventory = StageNativeInventory
  { inventoryInputBasis :: !StageNativeInputBasis
  , inventoryGroups :: !(Map.Map NativeGroupKey AdmittedHomeGroup)
  , inventorySelectedBindings :: !(Map.Map SymbolIdentity NativeBindingOwner)
  , inventoryCurrentNames :: !(Map.Map Name SymbolIdentity)
  , inventoryHomeUnits :: !(Set.Set T.Text)
  , inventoryNativeModules :: !(Set.Set ModuleOwnerKey)
  , inventoryNativeCoverage :: !(Map.Map (T.Text,T.Text) NativeCoverage)
  , inventoryEmittedModules :: ![AdmittedEmittedModule]
  , inventoryFinalized :: !FinalizedModuleArtifacts
  }

data TargetOutputRoots
  = ExecutableOutputRoots
      { executableEntry :: !SymbolIdentity
      , executableAdditionalEntries :: ![SymbolIdentity]
      , executableOptionalAuxiliaries :: ![SymbolIdentity]
      }
  | PrivateExecutableOutputRoots !SymbolIdentity ![SymbolIdentity] ![SymbolIdentity]
  | PrivateCheckedOnlyOutputRoots
  | DeclarationOutputRoots ![SymbolIdentity]
  | CheckedOnlyOutputRoots
  deriving (Eq, Show)

data TargetProjectionScope = TargetProjectionScope
  !StageNativeInventory !TargetOutputRoots !(Set.Set NativeGroupKey)

data TargetNativeSelection = TargetNativeSelection
  !TargetProjectionScope !(Set.Set NativeGroupKey) ![SymbolIdentity]
