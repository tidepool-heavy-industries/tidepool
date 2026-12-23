module Tidepool.StageNativeInventory
  ( StageNativeInputBasis, HomeModuleProjectionScope
  , StageNativeInventory, AdmittedHomeGroup, TargetProjectionScope, TargetNativeSelection, TargetOutputRoots(..)
  , requiredOutputRoots, privateTargetEntries, targetProjectionScope, targetLocalBinders, targetOriginalBindings, inventoryOriginalBinders, inventoryOriginalBindings
  , admittedDirectPackageIdentities, requiredAdmittedOriginalPackageDemand
  , OriginalDemandSeed(..), OriginalExternalDemand, emptyOriginalExternalDemand
  , originalExternalHomeGroups, originalExternalHomeImports, originalExternalPackageGlobals, originalExternalPriorHomeGroups
  , originalExternalHistoricalHomeImports
  , AdmittedSourceCandidate
  , basisOriginalBindings, basisOriginalBinders, basisWorldOriginalReferences
  , basisRecoverableCanonicalSource, homeModuleProjectionScope
  , homeProjectionKeepsGroup, HomeProjection(..), homeProjectionMode
  , NativeInventoryError(..)
  ) where

import Control.Exception (Exception)
import Control.Monad (foldM)
import qualified Data.Text as T
import qualified Data.Map.Strict as Map
import qualified Data.Set as Set
import Data.Maybe (isNothing, mapMaybe)
import Data.Word (Word32, Word64)
import GHC.Types.Name (Name, nameModule_maybe)
import GHC.Unit.Module (Module, moduleName, moduleNameString, moduleUnit)
import GHC.Unit.Types (unitString)
import GHC.Utils.Outputable (ppr, showSDocUnsafe)
import Tidepool.ExecutionSchema
  ( SymbolIdentity(..), NativeGroupKey(..), ModuleOwnerKey(..), NativeCoordinateError, NativeInputRow(..)
  , groupOrdinalWord, sha256HexText )
import Tidepool.ExactScope (WorldOriginalReference, nativeFragmentGroups)
import Tidepool.HomeProducts (CanonicalOriginalInput)
import Tidepool.StageNativeInventory.Internal

data NativeInventoryError
  = ImportedModuleCannotEmitHome !Module
  | ForeignHomeGroupBinder !Module !Name
  | MixedHomeGroupOwnership !Module
  | ConflictingHomeGroup !Module !Word32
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
  deriving (Eq)

instance Exception NativeInventoryError

instance Show NativeInventoryError where
  show (ImportedModuleCannotEmitHome owner) = "imported native module cannot emit HOME products: "
    ++ unitString (moduleUnit owner) ++ ":" ++ moduleNameString (moduleName owner)

  show (ForeignHomeGroupBinder owner name) = "HOME group contains a foreign binder in "
    ++ showSDocUnsafe (ppr owner) ++ ": " ++ showSDocUnsafe (ppr name)
  show (MixedHomeGroupOwnership owner) = "HOME recursive group mixes local and admitted native binders in "
    ++ showSDocUnsafe (ppr owner)
  show (ConflictingHomeGroup owner ordinal) = "HOME fragment differs from the admitted coordinate in "
    ++ showSDocUnsafe (ppr owner) ++ ": " ++ show ordinal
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

basisOriginalBindings :: StageNativeInputBasis -> Map.Map Name SymbolIdentity
basisOriginalBindings = Map.map fst . inputBasisBindings

basisOriginalBinders :: StageNativeInputBasis -> Set.Set SymbolIdentity
basisOriginalBinders basis = Set.union (Set.fromList (Map.elems (basisOriginalBindings basis)))
  (Map.keysSet (basisWorldOriginalReferences basis))

basisWorldOriginalReferences :: StageNativeInputBasis
  -> Map.Map SymbolIdentity WorldOriginalReference
basisWorldOriginalReferences basis = Map.fromList (visible ++ private)
  where
    visible = [(symbol,reference)
      | (symbol,WorldOriginalNativeInput reference) <- Map.elems (inputBasisBindings basis)]
    -- A recovered component can refer to a private helper of its defining
    -- module, absent from GHC's public Names. Use the supplied physical
    -- roster for that input, never the union with later stage extensions.
    private = [(symbol,reference)
      | WorldOriginalNativeModule reference coverage <- Map.elems (inputBasisImportedModules basis)
      , Just groups <- [nativeFragmentGroups coverage], binders <- Map.elems groups, symbol <- binders]

-- A physical fragment reserves its complete coordinate, including private
-- binders that are absent from GHC's interface. The canonical owner can still
-- supply other groups. Complete imported products are terminal.
basisRecoverableCanonicalSource :: StageNativeInputBasis -> Module -> Maybe CanonicalOriginalInput
basisRecoverableCanonicalSource basis owner = do
  _ <- either (const Nothing) Just (homeModuleProjectionScope basis owner)
  Map.lookup owner (inputBasisCanonicalSources basis)

homeModuleProjectionScope :: StageNativeInputBasis -> Module
  -> Either NativeInventoryError HomeModuleProjectionScope
homeModuleProjectionScope basis owner =
  case Map.lookup owner (inputBasisCoverage basis) of
    Nothing -> Right (HomeModuleProjectionScope basis owner InitialHome)
    Just coverage | Just groups <- nativeFragmentGroups coverage ->
      Right (HomeModuleProjectionScope basis owner (ExtendHome groups))
    Just _ -> Left (ImportedModuleCannotEmitHome owner)

homeProjectionMode :: HomeModuleProjectionScope -> HomeProjection
homeProjectionMode (HomeModuleProjectionScope _ _ projection) = projection

-- Check source ownership before retained-generation filtering. A recursive
-- group remains atomic. An inherited ordinal must still have exactly its
-- issued binders, even if none of them is a public Name in this module.
homeProjectionKeepsGroup :: HomeModuleProjectionScope -> Word32
  -> [(Name, Maybe Word64)] -> [SymbolIdentity] -> Either NativeInventoryError Bool
homeProjectionKeepsGroup (HomeModuleProjectionScope basis owner projection) ordinal binders identities = do
  let reserved = case projection of InitialHome -> Map.empty; ExtendHome groups -> groups
  imported <- traverse classify (map fst binders)
  case Map.lookup ordinal reserved of
    Just expected | identities == expected -> Right False
                  | otherwise -> Left (ConflictingHomeGroup owner ordinal)
    Nothing | and imported -> Right False
            | or imported -> Left (MixedHomeGroupOwnership owner)
            | otherwise -> Right (any (isNothing . snd) binders)
  where
    classify name
      | Map.member name (inputBasisBindings basis) = Right True
      | maybe True (== owner) (nameModule_maybe name) = Right False
      | otherwise = Left (ForeignHomeGroupBinder owner name)

inventoryOriginalBinders :: StageNativeInventory -> Set.Set SymbolIdentity
inventoryOriginalBinders = Map.keysSet . inventorySelectedBindings

requiredOutputRoots :: TargetOutputRoots -> [SymbolIdentity]
requiredOutputRoots (ExecutableOutputRoots entry additional _) = entry : additional
requiredOutputRoots (PrivateExecutableOutputRoots entry additional _) = entry : additional
requiredOutputRoots PrivateCheckedOnlyOutputRoots = []
requiredOutputRoots (DeclarationOutputRoots exports) = exports
requiredOutputRoots CheckedOnlyOutputRoots = []

-- Optional generated auxiliaries need not exist in every module. Every present
-- root retains its complete emitted group; borrowed groups cannot become local.
targetProjectionScope :: StageNativeInventory -> TargetOutputRoots
  -> Either NativeInventoryError TargetProjectionScope
targetProjectionScope inventory roots@(PrivateExecutableOutputRoots entry _ auxiliaries)
  | any ((/= owner entry) . owner) (requiredOutputRoots roots ++ auxiliaries)
    || owner entry `Set.member` inventoryNativeModules inventory =
      Left (NativeInventoryBinderConflict entry)
  | otherwise = Right (TargetProjectionScope inventory roots Set.empty)
  where
    owner identity = ModuleOwnerKey (symbolUnit identity) (symbolModule identity)
targetProjectionScope inventory roots = do
  required <- traverse requireCurrent (requiredOutputRoots roots)
  let optional = case roots of
        ExecutableOutputRoots _ _ auxiliaries -> mapMaybe currentGroup auxiliaries
        _ -> []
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

-- Private entries must be supplied by the prepared driver itself. No native
-- group, even an emitted one, can stand in for one of these roots.
privateTargetEntries :: TargetProjectionScope -> Maybe [SymbolIdentity]
privateTargetEntries (TargetProjectionScope _ roots@PrivateExecutableOutputRoots{} _) =
  Just (requiredOutputRoots roots)
privateTargetEntries _ = Nothing

-- Scope construction validated every local key against this same inventory.
-- Include recursive peers even when only one member was named as a root.
targetLocalBinders :: TargetProjectionScope -> Set.Set SymbolIdentity
targetLocalBinders (TargetProjectionScope inventory _ local) = Set.fromList
  [binder | key <- Set.toList local
    , binder <- admittedGroupBinders (inventoryGroups inventory Map.! key)]

targetOriginalBindings :: TargetProjectionScope -> Map.Map Name SymbolIdentity
targetOriginalBindings (TargetProjectionScope inventory _ local) = originalBindingsOutside inventory local

-- A withdrawn module has no local emitted groups. Its diagnostic projection
-- can import the same admitted Originals as an ordinary executable projection.
inventoryOriginalBindings :: StageNativeInventory -> Map.Map Name SymbolIdentity
inventoryOriginalBindings inventory = originalBindingsOutside inventory Set.empty

originalBindingsOutside :: StageNativeInventory -> Set.Set NativeGroupKey -> Map.Map Name SymbolIdentity
originalBindingsOutside inventory local = Map.union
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

-- Local definitions can select only the current inventory. They never acquire
-- external authority from an earlier stage merely by sharing its symbol.
data OriginalDemandSeed
  = ExternalOriginalReference SymbolIdentity
  | CurrentOriginalDefinition SymbolIdentity
  deriving (Eq, Show)

data OriginalExternalDemand = OriginalExternalDemand
  (Set.Set (String,String,Word)) [(T.Text,T.Text,Word,[SymbolIdentity])] [SymbolIdentity]
  (Map.Map NativeGroupCoordinate [SymbolIdentity]) (Map.Map NativeGroupKey [SymbolIdentity]) deriving (Eq, Show)

emptyOriginalExternalDemand :: OriginalExternalDemand
emptyOriginalExternalDemand = OriginalExternalDemand Set.empty [] [] Map.empty Map.empty

-- Only newly emitted groups contribute producer-sealed constructor and site metadata.
originalExternalHomeGroups :: OriginalExternalDemand -> Set.Set (String,String,Word)
originalExternalHomeGroups (OriginalExternalDemand groups _ _ _ _) = groups

originalExternalHomeImports :: OriginalExternalDemand -> [(T.Text,T.Text,Word,[SymbolIdentity])]
originalExternalHomeImports (OriginalExternalDemand _ imports _ _ _) = imports

originalExternalPackageGlobals :: OriginalExternalDemand -> [SymbolIdentity]
originalExternalPackageGlobals (OriginalExternalDemand _ _ packages _ _) = packages

originalExternalPriorHomeGroups :: OriginalExternalDemand -> Map.Map NativeGroupCoordinate [SymbolIdentity]
originalExternalPriorHomeGroups (OriginalExternalDemand _ _ _ prior _) = prior

originalExternalHistoricalHomeImports :: OriginalExternalDemand -> Map.Map NativeGroupKey [SymbolIdentity]
originalExternalHistoricalHomeImports (OriginalExternalDemand _ _ _ _ historical) = historical

-- Only target seeds resolve through the current namespace. A Source import
-- in an admitted group already names its exact child, including its version.
requiredAdmittedOriginalPackageDemand :: StageNativeInventory -> Set.Set SymbolIdentity
  -> [OriginalDemandSeed] -> Either NativeInventoryError OriginalExternalDemand
requiredAdmittedOriginalPackageDemand inventory retained seeds = do
  (roots,worldUses) <- foldM seed ([],[]) seeds
  reached <- visit Map.empty roots
  let nativeGroups = Map.toAscList reached
      current = Set.fromList
        [(T.unpack unit,T.unpack name,ordinal) | (key,group) <- nativeGroups
        , EmittedHomeGroupBacking{} <- [admittedGroupBacking group], let (unit,name,_,ordinal) = coordinate key]
      ordinary = [(unit,name,ordinal,imports) | (key,group) <- nativeGroups
        , case admittedGroupBacking group of
            PriorHomeGroupBacking{} -> False
            HistoricalHomeGroupBacking{} -> False
            _ -> True
        , let (unit,name,_,ordinal) = coordinate key
              imports = admittedDirectPackageIdentities group
        , not (null imports)]
      prior = Map.fromList
        [(coordinate key,admittedDirectPackageIdentities group)
        | (key,group) <- nativeGroups, PriorHomeGroupBacking{} <- [admittedGroupBacking group]]
      historical = Map.fromList
        [(key,imports) | (key,group) <- nativeGroups
        , HistoricalHomeGroupBacking{} <- [admittedGroupBacking group]
        , let imports = admittedDirectPackageIdentities group, not (null imports)]
      leaves = Set.fromList (worldUses ++
        [recordedInputIdentity row | group <- Map.elems reached, row <- admittedGroupInputs group
        , case recordedInputOwner row of
            WorldOriginalInput{} -> True
            ExternalPackageInput{} -> True
            _ -> False])
  pure (OriginalExternalDemand current ordinary (Set.toAscList leaves) prior historical)
  where
    seed state@(roots,uses) demand = case demand of
      CurrentOriginalDefinition identity -> case selected identity of
        Just (NativeHomeBinding key) -> case Map.lookup key (inventoryGroups inventory) of
          Just group | EmittedHomeGroupBacking{} <- admittedGroupBacking group -> Right (key:roots,uses)
          _ -> Left (TargetRootWithoutCurrentGroup identity)
        _ -> Left (TargetRootWithoutCurrentGroup identity)
      ExternalOriginalReference identity
        | identity `Set.member` retained -> Right state
        | otherwise -> case selected identity of
            Just (NativeHomeBinding key) -> Right (key:roots,uses)
            Just NativeWorldBinding{} -> Right (roots,identity:uses)
            Nothing
              | symbolUnit identity `Set.member` inventoryHomeUnits inventory
                  || ModuleOwnerKey (symbolUnit identity) (symbolModule identity) `Set.member` inventoryNativeModules inventory ->
                  Left (NativeInventoryMissingHomeBinding identity)
              -- Direct package references already belong to the target projection.
              | otherwise -> Right state
    selected identity = Map.lookup identity (inventorySelectedBindings inventory)
    visit seen [] = Right seen
    visit seen (key:remaining)
      | Map.member key seen = visit seen remaining
      | otherwise = do
          group <- maybe (Left (NativeInventoryMissingGroup key)) Right
            (Map.lookup key (inventoryGroups inventory))
          let children = [child | row <- admittedGroupInputs group, HomeGroupInput child <- [recordedInputOwner row]]
          visit (Map.insert key group seen) (children ++ remaining)
    coordinate key =
      let ModuleOwnerKey unit name = ngkOwner key
      in (unit,name,sha256HexText <$> ngkVersion key,groupOrdinalWord (ngkOrdinal key))
