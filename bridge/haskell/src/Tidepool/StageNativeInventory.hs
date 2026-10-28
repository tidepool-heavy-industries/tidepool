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
import GHC.Types.Name (Name, nameModule_maybe)
import GHC.Unit.Module (Module, moduleName, moduleNameString, moduleUnit)
import GHC.Unit.Types (unitString)
import GHC.Utils.Outputable (ppr, showSDocUnsafe)
import Tidepool.ExecutionSchema (SymbolIdentity)
import Tidepool.ExactScope (WorldOriginalReference)
import Tidepool.HomeProducts (CanonicalOriginalInput)
import Tidepool.StageNativeInventory.Internal

data NativeInventoryError
  = ImportedModuleCannotEmitHome !Module
  | ForeignHomeGroupBinder !Module !Name
  | MixedHomeGroupOwnership !Module
  | PriorNativeBindingWithoutCertificate !SymbolIdentity
  | PriorNativeInputConflict !String
  deriving (Eq)

instance Exception NativeInventoryError

instance Show NativeInventoryError where
  show (ImportedModuleCannotEmitHome owner) = "imported native module cannot emit HOME products: "
    ++ unitString (moduleUnit owner) ++ ":" ++ moduleNameString (moduleName owner)

  show (ForeignHomeGroupBinder owner name) = "HOME group contains a foreign binder in "
    ++ showSDocUnsafe (ppr owner) ++ ": " ++ showSDocUnsafe (ppr name)
  show (MixedHomeGroupOwnership owner) = "HOME recursive group mixes local and admitted native binders in "
    ++ showSDocUnsafe (ppr owner)
  show (PriorNativeBindingWithoutCertificate symbol) = "prior native Name lacks certified backing: " ++ show symbol

  show (PriorNativeInputConflict reason) = "prior native input conflict: " ++ reason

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

-- Ownership is checked before retained-generation filtering. A recursive
-- group remains atomic; partial native ownership cannot authorize its bodies.
homeProjectionKeepsGroup :: HomeModuleProjectionScope -> [(Name, Maybe Word64)]
  -> Either NativeInventoryError Bool
homeProjectionKeepsGroup (HomeModuleProjectionScope basis owner) binders = do
  imported <- traverse classify (map fst binders)
  if and imported then Right False
    else if or imported then Left (MixedHomeGroupOwnership owner)
    else Right (any (isNothing . snd) binders)
  where
    classify name
      | Map.member name (inputBasisBindings basis) = Right True
      | maybe True (== owner) (nameModule_maybe name) = Right False
      | otherwise = Left (ForeignHomeGroupBinder owner name)
