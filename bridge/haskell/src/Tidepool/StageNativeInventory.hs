module Tidepool.StageNativeInventory
  ( StageNativeInputBasis, HomeModuleProjectionScope
  , StageNativeInventory, AdmittedHomeGroup, TargetProjectionScope, TargetNativeSelection, TargetOutputRoots(..)
  , targetProjectionScope, targetOriginalBindings, inventoryOriginalBinders
  , admittedDirectPackageIdentities
  , AdmittedSourceCandidate
  , basisOriginalBindings, basisOriginalBinders, basisWorldOriginalReferences
  , basisRecoverableCanonicalSource, homeModuleProjectionScope
  , homeProjectionKeepsGroup
  , NativeInventoryError(..)
  ) where

import Control.Exception (Exception)
import qualified Data.Map.Strict as Map
import qualified Data.Set as Set
import Data.Maybe (isNothing, mapMaybe)
import Data.Word (Word64)
import GHC.Types.Name (Name, nameModule_maybe)
import GHC.Unit.Module (Module, moduleName, moduleNameString, moduleUnit)
import GHC.Unit.Types (unitString)
import GHC.Utils.Outputable (ppr, showSDocUnsafe)
import Tidepool.ExecutionSchema (SymbolIdentity, NativeGroupKey, NativeCoordinateError, NativeInputRow(..))
import Tidepool.ExactScope (WorldOriginalReference)
import Tidepool.HomeProducts (CanonicalOriginalInput)
import Tidepool.StageNativeInventory.Internal

data NativeInventoryError
  = ImportedModuleCannotEmitHome !Module
  | ForeignHomeGroupBinder !Module !Name
  | MixedHomeGroupOwnership !Module
  | PriorNativeBindingWithoutCertificate !SymbolIdentity
  | PriorNativeInputConflict !String
  | NativeInventoryCoordinateError !NativeCoordinateError
  | NativeInventoryGroupConflict !NativeGroupKey
  | NativeInventoryBinderConflict !SymbolIdentity
  | NativeInventoryMissingHomeBinding !SymbolIdentity
  | NativeInventoryMissingGroup !NativeGroupKey
  | TargetRootWithoutCurrentGroup !SymbolIdentity
  | NativeInventoryBackingFailure !String
  | NativeInventoryMissingPackageWitness !SymbolIdentity
  | NativeInventoryBackingUnavailable !NativeGroupKey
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
  show (NativeInventoryCoordinateError reason) = "invalid native coordinate: " ++ show reason
  show (NativeInventoryGroupConflict key) = "native group backing conflicts: " ++ show key
  show (NativeInventoryBinderConflict identity) = "native binder ownership conflicts: " ++ show identity
  show (NativeInventoryMissingHomeBinding identity) = "HOME input lacks an admitted native binding: " ++ show identity
  show (NativeInventoryMissingGroup key) = "native edge lacks its issued group: " ++ show key
  show (TargetRootWithoutCurrentGroup identity) = "target root lacks a current HOME group: " ++ show identity
  show (NativeInventoryBackingFailure reason) = "native inventory backing is invalid: " ++ reason
  show (NativeInventoryMissingPackageWitness identity) = "native input lacks its issued package witness: " ++ show identity
  show (NativeInventoryBackingUnavailable key) = "native overlap lacks issued backing identity: " ++ show key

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

inventoryOriginalBinders :: StageNativeInventory -> Set.Set SymbolIdentity
inventoryOriginalBinders = Map.keysSet . inventorySelectedBindings

-- Optional generated auxiliaries need not exist in every module. Every present
-- root retains its complete emitted group; borrowed groups cannot become local.
targetProjectionScope :: StageNativeInventory -> TargetOutputRoots
  -> Either NativeInventoryError TargetProjectionScope
targetProjectionScope inventory roots = do
  required <- traverse requireCurrent (case roots of
    ExecutableOutputRoots entry additional _ -> entry : additional
    DeclarationOutputRoots exports -> exports)
  let optional = case roots of
        ExecutableOutputRoots _ _ auxiliaries -> mapMaybe currentGroup auxiliaries
        DeclarationOutputRoots _ -> []
  pure (TargetProjectionScope inventory roots (Set.fromList (required ++ optional)))
  where
    currentGroup identity = do
      NativeHomeBinding key <- Map.lookup identity (inventorySelectedBindings inventory)
      group <- Map.lookup key (inventoryGroups inventory)
      case admittedGroupBacking group of
        EmittedHomeGroupBacking{} -> Just key
        _ -> Nothing
    requireCurrent identity = maybe (Left (TargetRootWithoutCurrentGroup identity)) Right
      (currentGroup identity)

targetOriginalBindings :: TargetProjectionScope -> Map.Map Name SymbolIdentity
targetOriginalBindings (TargetProjectionScope inventory _ local) = Map.union
  (basisOriginalBindings (inventoryInputBasis inventory))
  (Map.filter imported (inventoryCurrentNames inventory))
  where
    imported identity = case Map.lookup identity (inventorySelectedBindings inventory) of
      Just (NativeHomeBinding key) -> key `Set.notMember` local
      _ -> False

-- Witness order and repeated package occurrences are semantic evidence. This
-- view projects the recorded list without sorting or set conversion.
admittedDirectPackageIdentities :: AdmittedHomeGroup -> [SymbolIdentity]
admittedDirectPackageIdentities group =
  [recordedInputIdentity row | row <- admittedGroupInputs group
    , ExternalPackageInput _ <- [recordedInputOwner row]]
