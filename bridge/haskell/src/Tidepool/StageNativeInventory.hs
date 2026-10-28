module Tidepool.StageNativeInventory
  ( StageNativeInputBasis, HomeModuleProjectionScope
  , AdmittedSourceCandidate
  , basisOriginalBindings, basisOriginalBinders, basisWorldOriginalReferences
  , basisRecoverableCanonicalSource, homeModuleProjectionScope
  , homeProjectionKeepsGroup
  , NativeInventoryError(..)
  ) where

import Control.Exception (Exception)
import qualified Data.Map.Strict as Map
import qualified Data.Set as Set
import Data.Maybe (isNothing)
import Data.Word (Word64)
import GHC.Types.Name (Name)
import GHC.Unit.Module (Module, moduleName, moduleNameString, moduleUnit)
import GHC.Unit.Types (unitString)
import Tidepool.ExecutionSchema (SymbolIdentity)
import Tidepool.ExactScope (WorldOriginalReference)
import Tidepool.HomeProducts (CanonicalOriginalInput)
import Tidepool.StageNativeInventory.Internal

data NativeInventoryError = ImportedModuleCannotEmitHome !Module
  deriving (Eq)

instance Exception NativeInventoryError

instance Show NativeInventoryError where
  show (ImportedModuleCannotEmitHome owner) = "imported native module cannot emit HOME products: "
    ++ unitString (moduleUnit owner) ++ ":" ++ moduleNameString (moduleName owner)

basisOriginalBindings :: StageNativeInputBasis -> Map.Map Name SymbolIdentity
basisOriginalBindings = Map.map fst . inputBasisBindings

basisOriginalBinders :: StageNativeInputBasis -> Set.Set SymbolIdentity
basisOriginalBinders = Set.fromList . Map.elems . basisOriginalBindings

basisWorldOriginalReferences :: StageNativeInputBasis
  -> Map.Map SymbolIdentity WorldOriginalReference
basisWorldOriginalReferences basis = Map.fromList
  [(symbol, reference) | (symbol, WorldOriginalNativeInput reference) <- Map.elems (inputBasisBindings basis)]

-- Canonical interface observation remains available independently. Only the
-- HOME recovery view excludes owners already supplied by native inputs.
basisRecoverableCanonicalSource :: StageNativeInputBasis -> Module -> Maybe CanonicalOriginalInput
basisRecoverableCanonicalSource basis owner
  | importedModule basis owner = Nothing
  | otherwise = Map.lookup owner (inputBasisCanonicalSources basis)

homeModuleProjectionScope :: StageNativeInputBasis -> Module
  -> Either NativeInventoryError HomeModuleProjectionScope
homeModuleProjectionScope basis owner
  | importedModule basis owner = Left (ImportedModuleCannotEmitHome owner)
  | otherwise = Right (HomeModuleProjectionScope basis owner)

importedModule :: StageNativeInputBasis -> Module -> Bool
importedModule basis owner = Map.member owner (inputBasisImportedModules basis)

-- The entire recursive group stays local when any member needs a definition.
-- Retained generations are supplied by the projection's existing checked
-- generation owner; they do not turn an external Original into local HOME.
homeProjectionKeepsGroup :: HomeModuleProjectionScope -> [(Name, Maybe Word64)] -> Bool
homeProjectionKeepsGroup (HomeModuleProjectionScope _ _) = any (isNothing . snd)
