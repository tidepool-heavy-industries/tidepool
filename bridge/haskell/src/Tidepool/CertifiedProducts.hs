{-# LANGUAGE OverloadedStrings #-}
{-# LANGUAGE GADTs #-}
{-# LANGUAGE ScopedTypeVariables #-}

module Tidepool.CertifiedProducts
  ( encodeReceiptIdentity
  , encodeCertifiedProducts
  , CertifiedProductKind(..), TargetCertificationContext
  , encodeCertifiedOriginalProductsWithPrior
  , ItemPackageSelection, selectItemPackage, encodeCertifiedItemProductsWithInputs
  , issuePackageLinkIndex, historicalHomeGroups
  , validatePriorNativeInputs, certifiedStageNativeStore, nativeGlobalWitness, historicalNativeRecords, candidateNativeGlobalWitness, certifiedContextBinders, certifiedBinderInputClosure, certifiedOriginalReference, validatePriorHomeGroups
  , resolvePackageGlobal, resolvePackageGlobals, captureSelectedPackageWitnesses, homeInterfaceUsageOwners, readyNativeProductSourceSha256
  , PackageOccurrence, PackageLinks, PackageLinkIndex
  , emptyPackageLinks, emptyPackageLinkIndex, encodePackageLinks
  , validatePackageTargetRoots
  , OriginalUseClosureFailure(..), validateOriginalUseClosure, retainedInputClosureFromWitnesses
  , WitnessOwnerFor(..), CertifiedGroupFor(..), mergeCertifiedGroupObservations
  , NativeSourceSealFailure(..), mergeNativeSourceSeals, lookupNativeSourceSeal ) where

import Prelude hiding (product)
import Codec.CBOR.Encoding
  ( Encoding, encodeBool, encodeBytes, encodeListLen, encodeNull, encodeString, encodeWord
  , encodeWord64 )
import Codec.CBOR.Write (toStrictByteString)
import Control.Exception (IOException, try, evaluate)
import Control.Monad (foldM, forM, forM_, unless, when)
import qualified Crypto.Hash.SHA256 as SHA256
import qualified Data.ByteString as BS
import Data.Foldable (fold)
import Data.Bits (shiftR)
import Data.List (find, foldl', intercalate)
import qualified Data.Map.Strict as Map
import Data.Maybe (catMaybes)
import qualified Data.Set as Set
import Data.IORef (IORef, newIORef, modifyIORef', readIORef)
import qualified Data.Text as T
import qualified Data.Text.Encoding as TE
import Data.Word (Word32, Word64)
import GHC.Driver.Env (HscEnv, hsc_all_home_unit_ids)
import GHC.Unit.Module (Module, ModuleName, mkModule, mkModuleName, moduleUnit, moduleName)
import GHC.Unit.Module.ModIface (ModIface, mi_decls, mi_exports, mi_module)
import GHC.Unit.Module.Location (ml_hi_file)
import GHC.Unit.Types (stringToUnit, toUnitId)
import GHC.Iface.Syntax (IfaceDecl(..), ifaceDeclImplicitBndrs)
import GHC.Iface.Load (importDecl)
import GHC.Tc.Utils.Monad (initIfaceLoad)
import GHC.Types.Id (Id)
import GHC.Types.Name (Name, getName, nameModule_maybe, nameOccName, wiredInNameTyThing_maybe)
import GHC.Types.Name.Occurrence (OccName, mkVarOcc, isVarOcc)
import GHC.Types.Avail (availNames)
import GHC.Types.TyThing (TyThing(..), implicitTyThings)
import GHC.Data.Maybe (MaybeErr(..))
import Numeric (showHex)
import System.Mem.StableName (makeStableName)
import System.Directory (createDirectoryIfMissing)
import System.FilePath ((</>))

import Tidepool.StageNativeInventory (NativeInventoryError(..))
import qualified Tidepool.StageNativeInventory.Internal as Inventory
import Tidepool.StageNativeInventory.Internal
  ( CertifiedStageNativeStore(..), CertifiedNativeGroup(..), BorrowedBackingIdentity(..), StageNativeInputBasis(..), AdmittedNativeModule(..)
  , AdmittedNativeInput(..), AdmittedSourceCandidate(..) )

import Tidepool.ExecutionSource (WorkerExecutionSource, encodeWorkerExecutionSource)
import Tidepool.DependencyEvidence
  ( DependencyEvidence(..), DependencyModule(..), DependencySource(..)
  , ProductAvailability(..) )
import Tidepool.ExecutionSchema
  ( ConstructorDecl(..), ConstructorId(..), GlobalDecl(..), Group(..)
  , HeapBinding(..), HeapRhs(..), TopBinding(..), ProjectedGroup(..), ProjectedGroupBody(..)
  , ResultContract(..), RuntimeRep(..), Signature(..), SignatureId(..)
  , SymbolIdentity(..), WireProgram(..), WitnessOwnerFor(..), CertifiedGroupFor(..), GlobalWitnessFor, NativeInputRow(..), evaluationGuarantee, isGuaranteedEvaluated, projectedNativeInputRows, NativeRowError(..), Generation(..) )
import qualified Tidepool.ExecutionSchema as NativeKey
import Tidepool.ExecutionEncode (encodeWireProgram, moduleProductInput)
import Tidepool.ExecutionProjection
  ( PreparedPackageTarget, packageTargetName, packageTargetProgram, packageTargetImports
  , packageTargetOriginalImports, packageTargetPriorHomeImports, packageTargetHistoricalHomeImports, packageTargetLocalHomeBindings )
import Tidepool.ExactScope
  ( ExactInputOwner, reuseSupportEncoding, ExactScope , scopeAvailableNativeGroupObservations, scopeHistoricalNativeGroups, scopeHistoricalSourceRequirements, originalCarrier, scopeNativeOriginalResolution, scopeProducts, scopeInterfaces, ExactProduct(..), ExactOriginalGroup(..), scopeValueInterfaces
  , WorldOriginalReference, worldOriginalReferenceOwner, worldOriginalReferenceBindings
  , CanonicalInterfaceProof, canonicalCertificateSha256, canonicalSourceSha256, originalGroupFromProjected
  , canonicalInterfaceInput, canonicalProofOriginalBody )
import qualified Tidepool.EffectSchema as Effect
import Tidepool.CborEncode (encodeAsks)
import Tidepool.NativeOriginalCensus qualified as Native
import Tidepool.OriginalProductRoots
  ( ReconciledOriginalProducts, reconcileOriginalProducts, unrecoveredExactProducts
  , PriorHomeGroup )
import Tidepool.ModuleCandidates
  ( CandidateGlobal(..), CandidateGroup(..), ModuleCandidate(..) )
import Tidepool.PackageWitness
  ( PackageImportRoot(..), PackageImportEvidence(..), packageImportRoot, validatePackageImportRoot
  , decodeCapturedPackageImports )
import Tidepool.FatIface (readPackageInterface, readHomeInterface)
import Tidepool.ExactHydration
  ( ExactIfaceArtifact(..), OriginalInterfaceArtifacts, originalInterfaceSha256 )
import Tidepool.FinalizedModule (homeInterfaceUsageOwners)
import Tidepool.FinalizedModuleArtifacts
  ( FinalizedModuleArtifacts, encodeFinalizedModuleArtifacts, finalizedInterfaceSeals
  , finalizedLocalAdmissions, localFinalizedPackageEvidence )
import Tidepool.Timing (readTimingEnabled, emitCount)
import Tidepool.BoundedRead (readFileAtMost)
import Tidepool.RequestInputs (capturedRequestInputToken)
import Tidepool.ArtifactBytes (ArtifactBytes, FileOffer, DeliveredArtifact, deliverArtifact, deliveredBody, deliveredByHost, artifactBytes, artifactSha256, artifactLength, artifactDigestBytes, captureArtifactBytes)

data CertifiedProductKind = OrdinaryProductFacts | SegmentOriginalFacts

-- One producer-issued package occurrence. Its identity is the row position,
-- never its envelope SHA: two rows may share an envelope only under distinct
-- ordered child histories, and their identity remains their distinct id.
data PackageOccurrence = PackageOccurrence
  { packageOccurrenceEnvelopeSha256 :: !BS.ByteString
  , packageOccurrenceUnit :: !T.Text
  , packageOccurrenceModule :: !T.Text
  , packageOccurrenceDefiningInterfaceSha256 :: !BS.ByteString
  , packageOccurrenceDefiningVersionSha256 :: !BS.ByteString
  , packageOccurrenceImports :: [Word32]
  } deriving (Eq, Show)

-- The complete frozen linkage manifest. Target roots name the original
-- projection key. HOME roots qualify that key once more by unit, module and
-- original ordinal so equal module names from separate projections never merge.
-- Original-use roots retain the occurrence choices for external native demand;
-- Rust joins these exact uses to its already acquired group and slot obligations.
type HomePackageCoordinate = (T.Text, PriorHomeGroup)

data PackageLinks = PackageLinks
  { packageLinksStageId :: !BS.ByteString
  , packageLinksOccurrences :: [PackageOccurrence]
  , packageLinksTargetRoots :: Map.Map T.Text [Word32]
  , packageLinksHomeRoots :: Map.Map HomePackageCoordinate [Word32]
  , packageLinksOriginalRoots :: Map.Map (T.Text,WorldOriginalReference,SymbolIdentity) [(SymbolIdentity,Word32)]
  , packageLinksProducts :: [(FilePath, BS.ByteString)]
  } deriving (Eq, Show)

emptyPackageLinks :: PackageLinks
emptyPackageLinks = PackageLinks (packageLinkIndexStageId emptyPackageLinkIndex)
  [] Map.empty Map.empty Map.empty []

-- The stage owns one occurrence table. Each ordinary/item consumer retains its
-- ordered links, and fresh HOME groups retain the links issued by their actual
-- product projection.
data PackageLinkIndex = PackageLinkIndex
  { packageLinkIndexStageId :: !BS.ByteString
  , packageLinkIndexOccurrences :: [PackageOccurrence]
  , packageLinkIndexTargetOwners :: Map.Map T.Text (Map.Map SymbolIdentity Word32)
  , packageLinkIndexTargetRoots :: Map.Map T.Text [Word32]
  , packageLinkIndexHomeRoots :: Map.Map HomePackageCoordinate [Word32]
  , packageLinkIndexExpectedHomeRoots :: Set.Set HomePackageCoordinate
  , packageLinkIndexPriorHomeGroups :: Map.Map T.Text (Map.Map PriorHomeGroup [SymbolIdentity])
  , packageLinkIndexOriginalRoots :: Map.Map (T.Text,WorldOriginalReference,SymbolIdentity) [(SymbolIdentity,Word32)]
  , packageLinkIndexProducts :: [(FilePath, BS.ByteString)]
  } deriving (Eq, Show)

-- Original-only captures still seal their empty stage through the package issuer.
emptyPackageLinkIndex :: PackageLinkIndex
emptyPackageLinkIndex = case issuePackageLinkIndex [] Map.empty Map.empty Map.empty
    Set.empty Map.empty Map.empty [] of
  Right issued -> issued
  Left reason -> error ("empty package stage issuance failed: " ++ reason)

issuePackageLinkIndex
  :: [(BS.ByteString, T.Text, T.Text, BS.ByteString, BS.ByteString, [Word32])]
  -> Map.Map T.Text (Map.Map SymbolIdentity Word32)
  -> Map.Map T.Text [Word32]
  -> Map.Map HomePackageCoordinate [Word32]
  -> Set.Set HomePackageCoordinate
  -> Map.Map T.Text (Map.Map PriorHomeGroup [SymbolIdentity])
  -> Map.Map (T.Text,WorldOriginalReference,SymbolIdentity) [(SymbolIdentity,Word32)]
  -> [(FilePath, BS.ByteString)]
  -> Either String PackageLinkIndex
issuePackageLinkIndex occurrenceFacts owners targetRoots homeRoots expected priorHomeGroups originalRoots products
  | Map.keysSet homeRoots /= expected =
      Left "fresh HOME package roots are incomplete or crossed"
  | not (Map.keysSet priorHomeGroups `Set.isSubsetOf` Map.keysSet owners)
      || not (Set.fromList
        [(target,key) | (target,groups) <- Map.toAscList priorHomeGroups, key <- Map.keys groups] `Set.isSubsetOf` expected) =
      Left "prior HOME package roots name an unissued target or group"
  | any (\(envelope,unit,name,interface,version,_) ->
      BS.length envelope /= 32
        || BS.length interface /= 32
        || BS.length version /= 32
        || T.null unit
        || T.null name) occurrenceFacts =
      Left "package occurrence contains malformed immutable facts"
  | Map.keysSet targetRoots /= Map.keysSet owners =
      Left "package target roots do not cover their target owners"
  | any (any (>= fromIntegral (length occurrenceFacts))) (Map.elems owners) =
      Left "package target owner is out of range"
  | any (any (>= fromIntegral (length occurrenceFacts))) (Map.elems targetRoots) =
      Left "package target root is out of range"
  | any (\(_,_,_,_,_,imports) ->
      any (>= fromIntegral (length occurrenceFacts)) imports) occurrenceFacts =
      Left "package occurrence import is out of range"
  | any (any (>= fromIntegral (length occurrenceFacts))) (Map.elems homeRoots) =
      Left "fresh HOME package root is out of range"
  | not (all (\(target,_) -> Map.member target owners) (Set.toList expected)) =
      Left "fresh HOME package root names an unissued target"
  | any (\((target,_,_),roots) -> Map.notMember target owners
      || map fst roots /= Set.toAscList (Set.fromList (map fst roots))
      || any ((>= fromIntegral (length occurrenceFacts)) . snd) roots)
      (Map.toAscList originalRoots) =
      Left "Original use package roots are invalid or name an unissued target"
  | any (\(_, seal) -> BS.length seal /= 32) products =
      Left "package product seal is malformed"
  | otherwise =
      let occurrences = [PackageOccurrence envelope unit name interface version imports
                        | (envelope,unit,name,interface,version,imports) <- occurrenceFacts]
          stageId = packageStageIdentity occurrences targetRoots homeRoots originalRoots products
      in Right (PackageLinkIndex stageId occurrences owners targetRoots homeRoots expected priorHomeGroups originalRoots products)

encodePackageLinks :: PackageLinks -> Encoding
encodePackageLinks links = array
  [ encodeWord 5
  , encodeBytes (packageLinksStageId links)
  , list encodeOccurrenceRow (zip [0 :: Word32 ..] (packageLinksOccurrences links))
  , list encodeTargetRoots (Map.toAscList (packageLinksTargetRoots links))
  , list encodeHomePackageRoot (Map.toAscList (packageLinksHomeRoots links))
  , list encodeOriginalUseRoot (Map.toAscList (packageLinksOriginalRoots links))
  , list encodeProduct (packageLinksProducts links)
  ]
  where
    encodeOccurrenceRow (index, occurrence) = array
      [ encodeWord (fromIntegral index)
      , encodeBytes (packageOccurrenceEnvelopeSha256 occurrence)
      , encodeString (packageOccurrenceUnit occurrence)
      , encodeString (packageOccurrenceModule occurrence)
      , encodeBytes (packageOccurrenceDefiningInterfaceSha256 occurrence)
      , encodeBytes (packageOccurrenceDefiningVersionSha256 occurrence)
      , list encodeLink (packageOccurrenceImports occurrence)
      ]
    encodeTargetRoots (target, roots) = array
      [encodeString target, list encodeLink roots]
    encodeProduct (path, seal) =
      array [encodeString (T.pack path), encodeBytes seal]

-- The stage digest, stage manifest, and item selection commit to identical HOME
-- coordinates. Older versionless coordinates retain their original encoding.
encodeHomePackageRoot :: (HomePackageCoordinate, [Word32]) -> Encoding
encodeHomePackageRoot ((target,(unit,name,version,ordinal)),roots) = array
  [ array ([encodeString target,encodeString unit,encodeString name]
      ++ maybe [] (pure . encodeString) version ++ [encodeWord ordinal])
  , list encodeLink roots ]

historicalHomeGroups :: PreparedPackageTarget -> Map.Map PriorHomeGroup [SymbolIdentity]
historicalHomeGroups target = Map.fromList
  [ ((unit,name,NativeKey.sha256HexText <$> version,NativeKey.groupOrdinalWord ordinal),identities)
  | (NativeKey.NativeGroupKey (NativeKey.ModuleOwnerKey unit name) version ordinal,identities)
      <- Map.toAscList (packageTargetHistoricalHomeImports target) ]

encodeLink :: Word32 -> Encoding
encodeLink occurrence =
  array [encodeString "local", encodeWord (fromIntegral occurrence)]

encodeOriginalUseRoot
  :: ((T.Text,WorldOriginalReference,SymbolIdentity),[(SymbolIdentity,Word32)]) -> Encoding
encodeOriginalUseRoot ((target,reference,binder),roots) = array
  [ array [encodeString target,encodeOriginalUse reference binder]
  , list (\(identity,occurrence) -> array [encodeReceiptIdentity identity,encodeLink occurrence]) roots
  ]

encodeOriginalUse :: WorldOriginalReference -> SymbolIdentity -> Encoding
encodeOriginalUse reference binder =
  let (unit,name) = worldOriginalReferenceOwner reference
      (interface,original) = worldOriginalReferenceBindings reference
      binding (artifact,scope) = array [encodeBytes artifact,encodeBytes scope]
  in array [encodeString unit,encodeString name,binding interface,binding original,encodeReceiptIdentity binder]

packageStageIdentity
  :: [PackageOccurrence]
  -> Map.Map T.Text [Word32]
  -> Map.Map HomePackageCoordinate [Word32]
  -> Map.Map (T.Text,WorldOriginalReference,SymbolIdentity) [(SymbolIdentity,Word32)]
  -> [(FilePath, BS.ByteString)]
  -> BS.ByteString
packageStageIdentity occurrences targetRoots homeRoots originalRoots products = SHA256.hash
  (toStrictByteString (array
    [ encodeWord 2
    , list encodeOccurrence occurrences
    , list encodeTarget (Map.toAscList targetRoots)
    , list encodeHomePackageRoot (Map.toAscList homeRoots)
    , list encodeOriginalUseRoot (Map.toAscList originalRoots)
    , list encodeProduct products
    ]))
  where
    encodeOccurrence occurrence = array
      [ encodeBytes (packageOccurrenceEnvelopeSha256 occurrence)
      , encodeString (packageOccurrenceUnit occurrence)
      , encodeString (packageOccurrenceModule occurrence)
      , encodeBytes (packageOccurrenceDefiningInterfaceSha256 occurrence)
      , encodeBytes (packageOccurrenceDefiningVersionSha256 occurrence)
      , list encodeLink (packageOccurrenceImports occurrence)
      ]
    encodeTarget (target, roots) = array
      [encodeString target, list encodeLink roots]
    encodeProduct (path, seal) = array [encodeString (T.pack path),encodeBytes seal]

validatePackageTargetRoots
  :: Map.Map T.Text [Word32]
  -> Map.Map T.Text [Word32]
  -> Either String ()
validatePackageTargetRoots expected produced =
  if expected == produced
    then Right ()
    else Left "target package roots changed after stage identity issuance"

data TargetCertificationContext = TargetCertificationContext
  { targetNativeStore :: !CertifiedStageNativeStore
  , targetHomeModules :: Set.Set (T.Text,T.Text)
  , targetModulePackages :: Map.Map (T.Text,T.Text) (FilePath,T.Text)
  , targetHeldPackagePaths :: !(Set.Set FilePath)
  , targetBinderAvailability :: Set.Set SymbolIdentity
  , targetInterfaceSeals :: Map.Map (T.Text,T.Text) T.Text
  , targetPackageLinkIndex :: PackageLinkIndex
  }

certifiedStageNativeStore :: TargetCertificationContext -> CertifiedStageNativeStore
certifiedStageNativeStore = targetNativeStore

targetBinderOwners :: TargetCertificationContext -> Map.Map SymbolIdentity BinderOwner
targetBinderOwners = certifiedNativeBinderOwners . targetNativeStore

targetOriginalReferences :: TargetCertificationContext -> Map.Map SymbolIdentity WorldOriginalReference
targetOriginalReferences = certifiedNativeReferences . targetNativeStore

targetNativeOwners :: TargetCertificationContext -> Set.Set (T.Text,T.Text)
targetNativeOwners = certifiedNativeModuleOwners . targetNativeStore

targetGroupWitnesses :: TargetCertificationContext -> Map.Map BinderOwner (CertifiedGroupFor WorldOriginalReference)
targetGroupWitnesses = Map.map certifiedNativeGroupEvidence . certifiedNativeGroups . targetNativeStore

lookupTargetGroup :: TargetCertificationContext -> BinderOwner -> Maybe (CertifiedGroupFor WorldOriginalReference)
lookupTargetGroup context coordinate = certifiedNativeGroupEvidence <$>
  Map.lookup coordinate (certifiedNativeGroups (targetNativeStore context))

targetNativeSourceSeals :: TargetCertificationContext -> NativeSourceSeals
targetNativeSourceSeals = certifiedNativeSourceSeals . targetNativeStore

-- Reconcile admitted native observations before their compiler Names share a
-- basis. Candidate observations retain the issuer's historical owners.
validatePriorNativeInputs :: TargetCertificationContext -> StageNativeInputBasis
  -> IO (Either NativeInventoryError ())
validatePriorNativeInputs prior basis = fmap (either (Left . PriorNativeInputConflict) Right) $ do
  let modules = Map.elems (inputBasisImportedModules basis)
      admissions = [admission | CandidateNativeModule admission <- modules]
      candidates = map admittedCandidateOriginal admissions
      exactInputs = [(scope,product) | ExactNativeModule scope product <- modules]
  keyedExact <- forM exactInputs $ \(scope,product) -> do
    key <- evaluate scope >>= makeStableName
    pure (key,scope,product)
  let scopes = foldr (\(key,scope,_) known ->
        if any ((== key) . fst) known then known else (key,scope):known) [] keyedExact
      scopeObservations = [(key,scopeAvailableNativeGroupObservations scope) | (key,scope) <- scopes]
      candidateRows = [((T.pack (candidateUnit candidate),T.pack (candidateModule candidate),
          Just (T.pack (candidateModuleVersion candidate)),Native.nativeGroupOrdinal group),group)
        | admission <- admissions, let candidate = admittedCandidateOriginal admission
        , group <- Native.nativeCensusGroupObservations (admittedCandidateNativeCensus admission)]
      exactRows = [((T.pack (originalUnit product),T.pack (originalModule product),
          Just (T.pack (originalVersion product)),originalOrdinal group),group)
        | (_,product) <- exactInputs, group <- originalGroups product]
      binderRows = [(binder,coordinate) | (coordinate,group) <- candidateRows,binder <- Native.nativeGroupBinders group]
        ++ [(binder,coordinate) | (coordinate,group) <- exactRows,binder <- originalBinders group]
      owners = Map.fromList binderRows
      references = Map.fromList [(symbol,reference)
        | (symbol,WorldOriginalNativeInput reference) <- Map.elems (inputBasisBindings basis)]
      worldOwners = Map.fromList [(worldOriginalReferenceOwner reference,reference)
        | WorldOriginalNativeModule reference <- modules]
      priorOwners = targetBinderOwners prior
      priorReferences = targetOriginalReferences prior
      conflicts = maybe [] pure (duplicateOriginalBinder binderRows)
        ++ nativeOwnerConflicts owners references priorOwners priorReferences
        ++ [PriorOriginalReferenceConflict symbol old current
           | (symbol,old) <- Map.toAscList priorReferences
           , Just current <- [Map.lookup (worldOriginalReferenceOwner old) worldOwners],old /= current]
      exactObservations = fmap concat $ forM keyedExact $ \(key,scope,product) -> do
        observed <- maybe (Left "exact native backing lost its scope observation") id (lookup key scopeObservations)
        groups <- maybe (Left "exact native backing differs from its admitted product") Right (lookup product observed)
        forM groups $ \group -> do
          globals <- forM (zip [0..] (Native.nativeGroupGlobals group)) $ \(index,global) ->
            nativeGlobalWitness scope (originalCarrier product) (Native.nativeGroupOrdinal group) index global
          pure ((T.pack (originalUnit product),T.pack (originalModule product),
            Just (T.pack (originalVersion product)),Native.nativeGroupOrdinal group),
            CertifiedGroup (Native.nativeGroupBinders group) globals)
      mergeObservedGroups = foldM (\known (coordinate,group) ->
        mergeCertifiedGroupObservations known (Map.singleton coordinate group))
      priorSelections = [(symbol,store) | (symbol,PriorNativeInput store) <- Map.elems (inputBasisBindings basis)]
      validatePriorSelection (symbol,store) = do
        unless (Map.lookup symbol (certifiedNativeBinderOwners store) == Map.lookup symbol priorOwners
            && Map.lookup symbol (certifiedNativeReferences store) == Map.lookup symbol priorReferences)
          (Left ("prior native selection changed: " ++ show symbol))
        forM_ (Map.lookup symbol (certifiedNativeBinderOwners store)) $ \coordinate@(unit,name,version,_) -> do
          unless (Map.lookup coordinate (certifiedNativeGroups store) == Map.lookup coordinate (certifiedNativeGroups (targetNativeStore prior))
              && Map.lookup (unit,name,version) (certifiedNativeSourceSeals store)
                == Map.lookup (unit,name,version) (targetNativeSourceSeals prior))
            (Left ("prior native witness changed: " ++ show coordinate))
      preflight = do
        case conflicts of
          first:_ -> Left (renderOriginalInventoryRefusal first)
          [] -> Right ()
        mapM_ validatePriorSelection priorSelections
        currentExact <- exactObservations
        _ <- mergeObservedGroups (targetGroupWitnesses prior) currentExact
        let exactSeals = Map.fromList
              [((T.pack (originalUnit product),T.pack (originalModule product),Just (T.pack (originalVersion product))),
                (T.pack (originalVersion product),T.pack (originalIfaceSha256 product),T.pack (originalProductSha256 product)))
              | (_,product) <- exactInputs]
        seals <- renderNativeSourceSealResult (mergeNativeSourceSeals (targetNativeSourceSeals prior) exactSeals)
        _ <- renderNativeSourceSealResult (admittedNativeSourceSeals Nothing candidates >>= mergeNativeSourceSeals seals)
        Right ()
  pure $ do
    preflight
    current <- forM
      [(coordinate,group) | (coordinate,group) <- candidateRows
        ,Map.member coordinate (certifiedNativeGroups (targetNativeStore prior))] $ \(coordinate,group) -> do
      globals <- traverse candidateNativeGlobalWitness (Native.nativeGroupGlobals group)
      Right (coordinate,CertifiedGroup (Native.nativeGroupBinders group) globals)
    _ <- mergeObservedGroups (targetGroupWitnesses prior) current
    Right ()

-- These are observations, not a source of compilation or certificate authority.
data OriginalUseClosureFailure reference
  = OriginalUseMissingLocalBinding SymbolIdentity
  | OriginalUseMissingGroup BinderOwner
  | OriginalUseSourceOwnerMismatch SymbolIdentity BinderOwner
  | OriginalUseKeysDiffer Int Int [(reference,SymbolIdentity)] [(reference,SymbolIdentity)]
  deriving (Eq, Show)

validateOriginalUseClosure
  :: Ord reference => Map.Map SymbolIdentity BinderOwner
  -> Map.Map BinderOwner (CertifiedGroupFor reference)
  -> Set.Set SymbolIdentity
  -> [GlobalWitnessFor reference]
  -> Set.Set (reference,SymbolIdentity)
  -> Either (OriginalUseClosureFailure reference) ()
validateOriginalUseClosure binders groups = validateOriginalUseClosureUsing binders (`Map.lookup` groups)

validateOriginalUseClosureUsing
  :: Ord reference => Map.Map SymbolIdentity BinderOwner
  -> (BinderOwner -> Maybe (CertifiedGroupFor reference))
  -> Set.Set SymbolIdentity -> [GlobalWitnessFor reference] -> Set.Set (reference,SymbolIdentity)
  -> Either (OriginalUseClosureFailure reference) ()
validateOriginalUseClosureUsing binders lookupGroup localBindings witnesses declared = do
  roots <- forM (Set.toAscList localBindings) $ \identity ->
    maybe (Left (OriginalUseMissingLocalBinding identity)) Right (Map.lookup identity binders)
  actual <- visit Set.empty Set.empty roots witnesses
  unless (actual == declared)
    (Left (OriginalUseKeysDiffer (Set.size (actual `Set.difference` declared))
      (Set.size (declared `Set.difference` actual))
      (take 3 (Set.toAscList (actual `Set.difference` declared)))
      (take 3 (Set.toAscList (declared `Set.difference` actual)))))
  where
    visit seen uses pending (NativeInputRow identity _ _ _ owner:rest) = case owner of
      OriginalBindingOwner reference -> visit seen (Set.insert (reference,identity) uses) pending rest
      SourceOwner unit name version ordinal -> do
        let coordinate = (unit,name,version,ordinal)
        group <- maybe (Left (OriginalUseMissingGroup coordinate)) Right (lookupGroup coordinate)
        unless (identity `elem` certifiedGroupBinders group)
          (Left (OriginalUseSourceOwnerMismatch identity coordinate))
        visit seen uses (coordinate:pending) rest
      _ -> visit seen uses pending rest
    visit _ uses [] [] = Right uses
    visit seen uses (coordinate:pending) []
      | coordinate `Set.member` seen = visit seen uses pending []
      | otherwise = do
          imports <- maybe (Left (OriginalUseMissingGroup coordinate)) Right (lookupGroup coordinate)
          visit (Set.insert coordinate seen) uses pending (certifiedGroupGlobals imports)

validateTargetOriginalUses :: T.Text -> TargetCertificationContext -> Set.Set SymbolIdentity
  -> [GlobalWitness] -> Set.Set (WorldOriginalReference,SymbolIdentity) -> Either String ()
validateTargetOriginalUses target context =
  validateTargetOriginalUsesUsing target (targetBinderOwners context) (lookupTargetGroup context)

validateTargetOriginalUsesUsing :: T.Text -> Map.Map SymbolIdentity BinderOwner
  -> (BinderOwner -> Maybe (CertifiedGroupFor WorldOriginalReference)) -> Set.Set SymbolIdentity
  -> [GlobalWitness] -> Set.Set (WorldOriginalReference,SymbolIdentity) -> Either String ()
validateTargetOriginalUsesUsing target binders lookupGroup roots witnesses declared =
  case validateOriginalUseClosureUsing binders lookupGroup roots witnesses declared of
    Right () -> Right ()
    Left failure -> Left $ "Original use target " ++ take 160 (T.unpack target) ++ ": " ++ case failure of
      OriginalUseMissingLocalBinding identity -> "closure lacks local HOME binding " ++ take 320 (show identity)
      OriginalUseMissingGroup coordinate -> "closure lacks certified HOME group " ++ take 320 (show coordinate)
      OriginalUseSourceOwnerMismatch identity expected -> "source dependency is absent from its exact destination group: "
        ++ take 640 (show (identity,expected))
      OriginalUseKeysDiffer missing extra missingSample extraSample -> "keys differ from final executable closure: missing="
        ++ show missing ++ "; extra=" ++ show extra
        ++ "; missing sample=" ++ take 640 (show missingSample)
        ++ "; extra sample=" ++ take 640 (show extraSample)

-- Census observations retain every field of an authenticated native global.
-- They add context topology only; emitted module and target rows remain local.
nativeGlobalWitness :: ExactScope -> Native.HomeOwner -> Word -> Word
  -> Native.NativeGlobalObservation -> Either String GlobalWitness
nativeGlobalWitness scope owner ordinal index global = do
  case Native.nativeGlobalImport global of
      Native.NativeOriginalBindingImport{} -> do
        (unit,name,version,targetOrdinal) <- scopeNativeOriginalResolution scope owner ordinal index global
        Right (nativeObservedWitness global (SourceOwner (T.pack unit) (T.pack name) (Just (T.pack version)) targetOrdinal))
      _ -> candidateNativeGlobalWitness global

-- Dependency-only observations live in the versioned group store; their
-- binders never enter the selected Name map or emitted certificate rows.
historicalNativeRecords :: ExactScope -> Either String [(BinderOwner,CertifiedNativeGroup)]
historicalNativeRecords scope = fmap concat $ forM (scopeHistoricalNativeGroups scope) $
  \(carrier@(unit,name,version,iface,native),groups) -> forM groups $ \group -> do
    let ordinal = Native.nativeGroupOrdinal group
        coordinate = (T.pack unit,T.pack name,Just (T.pack version),ordinal)
    globals <- forM (zip [0..] (Native.nativeGroupGlobals group)) $ \(index,global) ->
      nativeGlobalWitness scope carrier ordinal index global
    record <- certifiedNativeGroup coordinate (Just (T.pack version)) (T.pack iface) (T.pack native)
      (CertifiedGroup (Native.nativeGroupBinders group) globals)
    pure (coordinate,record)

-- Candidates retain native census imports, not a new classification through the
-- receiving symbol namespace. Direct Original references require continuation
-- authority and cannot originate in a context-free source candidate.
candidateNativeGlobalWitness :: Native.NativeGlobalObservation -> Either String GlobalWitness
candidateNativeGlobalWitness global = do
  owner <- case Native.nativeGlobalImport global of
      Native.NativeSourceImport unit name version ordinal _ ->
        Right (SourceOwner (T.pack unit) (T.pack name) (Just (T.pack version)) ordinal)
      Native.NativeRetainedImport _ generation -> Right (RetainedOwner generation)
      Native.NativePackageImport unit name seal _ -> Right (PackageOwner (T.pack unit) (T.pack name) (T.pack seal))
      Native.NativeOriginalBindingImport{} -> Left "source candidate contains a direct Original binding import"
  Right (nativeObservedWitness global owner)

candidateCensusGroup :: AdmittedSourceCandidate -> Word -> Either String Native.NativeGroupObservation
candidateCensusGroup admission ordinal = case
    Native.nativeCensusGroupAt (admittedCandidateNativeCensus admission) ordinal of
  Just group -> Right group
  Nothing -> Left "admitted candidate lost its unique native census group"

-- Package occurrences still observe the receiving byte custody. They must
-- agree with the recorded defining owner. Admitted sidecar roots separately
-- retain lexical facades and need not name that defining module.
-- Source/Retained owners are never reclassified through the receiving maps.
certifyCandidateGlobalWitness :: PackageWitnessResolver -> IORef [PackageWitness]
  -> Native.NativeGlobalObservation -> IO (Either String GlobalWitness)
certifyCandidateGlobalWitness resolvePackage packageRef global = case candidateNativeGlobalWitness global of
  Left reason -> pure (Left reason)
  Right witness@(NativeInputRow identity _ _ _ owner) -> case owner of
    PackageOwner{} -> do
      observed <- packageOwner resolvePackage packageRef identity
      pure $ do
        actual <- observed
        unless (actual == owner) (Left "candidate package witness differs from its recorded owner")
        Right witness
    _ -> pure (Right witness)

validateSourceBacking :: TargetCertificationContext -> [(Native.HomeOwner,Word,SymbolIdentity)] -> Either String ()
validateSourceBacking context requirements =
  forM_ requirements $ \((unit,name,version,iface,native),ordinal,binder) -> do
    let coordinate = (T.pack unit,T.pack name,Just (T.pack version),ordinal)
    validateSourceWitnessOwner context binder coordinate
    record <- maybe (Left "source witness lacks native backing") Right
      (Map.lookup coordinate (certifiedNativeGroups (targetNativeStore context)))
    let backing = certifiedNativeGroupBacking record
    unless (fmap NativeKey.sha256HexText (borrowedActualVersion backing) == Just (T.pack version)
        && NativeKey.sha256HexText (borrowedInterfaceSeal backing) == T.pack iface
        && NativeKey.sha256HexText (borrowedNativeSeal backing) == T.pack native)
      (Left "source witness differs from its admitted physical backing")

nativeObservedWitness :: Native.NativeGlobalObservation -> WitnessOwner -> GlobalWitness
nativeObservedWitness global owner = NativeInputRow (Native.nativeGlobalIdentity global) (Native.nativeGlobalRep global)
  (Native.nativeGlobalSignature global) (evaluationGuarantee (Native.nativeGlobalEvaluated global)) owner

mergeCertifiedGroupObservations :: Eq reference => Map.Map BinderOwner (CertifiedGroupFor reference)
  -> Map.Map BinderOwner (CertifiedGroupFor reference)
  -> Either String (Map.Map BinderOwner (CertifiedGroupFor reference))
mergeCertifiedGroupObservations left right = Map.foldlWithKey' insert (Right left) right
  where
    insert result coordinate witnesses = do
      groups <- result
      case Map.lookup coordinate groups of
        Just previous | previous /= witnesses -> Left
          ("certified native group observations conflict: " ++ show coordinate)
        _ -> Right (Map.insert coordinate witnesses groups)

-- The certifier associates the actual physical carrier with the independently
-- checked ordered witness. Absence of a finalized version is explicit; absence
-- of the carrier's interface/native byte seals cannot produce this record.
certifiedNativeGroup :: BinderOwner -> Maybe T.Text -> T.Text -> T.Text
  -> CertifiedGroupFor WorldOriginalReference -> Either String CertifiedNativeGroup
certifiedNativeGroup (unit,name,version,ordinal) actualVersion iface native evidence = do
  unless (maybe True (\expected -> actualVersion == Just expected) version)
    (Left "certified native coordinate differs from its physical version")
  let checked = either (Left . show) Right
  key <- NativeKey.NativeGroupKey (NativeKey.ModuleOwnerKey unit name)
    <$> traverse (checked . NativeKey.parseSha256Hex) version
    <*> checked (NativeKey.checkedGroupOrdinal ordinal)
  backing <- BorrowedBackingIdentity key
    <$> traverse (checked . NativeKey.parseSha256Hex) actualVersion
    <*> checked (NativeKey.parseSha256Hex iface)
    <*> checked (NativeKey.parseSha256Hex native)
  Right (CertifiedNativeGroup evidence backing)

mergeCertifiedNativeGroups :: Map.Map BinderOwner CertifiedNativeGroup
  -> Map.Map BinderOwner CertifiedNativeGroup -> Either String (Map.Map BinderOwner CertifiedNativeGroup)
mergeCertifiedNativeGroups = Map.foldlWithKey' insert . Right
  where
    insert result coordinate record = do
      groups <- result
      case Map.lookup coordinate groups of
        Just previous | previous /= record -> Left
          ("certified native group backing or observations conflict: " ++ show coordinate)
        _ -> Right (Map.insert coordinate record groups)

validateSourceWitnessOwner :: TargetCertificationContext -> SymbolIdentity -> BinderOwner -> Either String ()
validateSourceWitnessOwner context identity coordinate = do
  group <- maybe (Left ("source dependency lacks its exact certified group: " ++ show coordinate)) Right
    (lookupTargetGroup context coordinate)
  unless (identity `elem` certifiedGroupBinders group)
    (Left ("source dependency is absent from its exact certified group: " ++ show (identity,coordinate)))

certifiedGroupWitnesses :: TargetCertificationContext -> BinderOwner -> Either String [GlobalWitness]
certifiedGroupWitnesses context coordinate = do
  group <- maybe (Left ("closure lacks certified native group: " ++ show coordinate)) Right
    (lookupTargetGroup context coordinate)
  let witnesses = certifiedGroupGlobals group
  forM_ witnesses $ \(NativeInputRow identity _ _ _ owner) -> case owner of
    SourceOwner unit name version ordinal ->
      validateSourceWitnessOwner context identity (unit,name,version,ordinal)
    _ -> Right ()
  pure witnesses

-- A checked item's exact program and selected roots, bound to the immutable
-- stage certificate that owns the occurrence table. The item does not copy that
-- table; consumers authenticate this reference before selecting its closure.
data ItemPackageSelection = ItemPackageSelection
  { itemSelectionProgram :: WireProgram
  , itemSelectionStageSha256 :: !BS.ByteString
  , itemSelectionTarget :: !T.Text
  , itemSelectionTargetRoots :: [Word32]
  , itemSelectionHomeRoots :: Map.Map HomePackageCoordinate [Word32]
  , itemSelectionLocalHomeBindings :: Set.Set SymbolIdentity
  , itemSelectionOriginalRoots :: Map.Map (T.Text,WorldOriginalReference,SymbolIdentity) [(SymbolIdentity,Word32)]
  }

selectItemPackage :: TargetCertificationContext -> PreparedPackageTarget
  -> Either String ItemPackageSelection
selectItemPackage context target = do
  let index = targetPackageLinkIndex context
      name = packageTargetName target
      owners = Map.findWithDefault Map.empty name (packageLinkIndexTargetOwners index)
      expected = packageTargetImports target
  selectedRoots <- forM expected $ \identity ->
    maybe (Left ("item target package import lacks occurrence: " ++ show identity))
      Right
      (Map.lookup identity owners)
  let originalRoots = Map.filterWithKey (\(targetName,_,_) _ -> targetName == name)
        (packageLinkIndexOriginalRoots index)
      originalIdentities = Map.fromList
        [ ((reference,binder),map fst roots)
        | ((_,reference,binder),roots) <- Map.toAscList originalRoots ]
  unless (originalIdentities == packageTargetOriginalImports target)
    (Left "item Original use package roots differ from its issued target")
  unless (Map.findWithDefault Map.empty name (packageLinkIndexPriorHomeGroups index)
      == packageTargetPriorHomeImports target)
    (Left "item prior HOME package roots differ from its issued target")
  pure ItemPackageSelection
    { itemSelectionProgram = packageTargetProgram target
    , itemSelectionStageSha256 = packageLinkIndexStageId index
    , itemSelectionTarget = name
    , itemSelectionTargetRoots = selectedRoots
    , itemSelectionHomeRoots = Map.fromList
        [ ((homeTarget,coordinate), roots)
        | ((homeTarget,coordinate), roots) <-
            Map.toAscList (packageLinkIndexHomeRoots index)
        , homeTarget == name ]
    , itemSelectionLocalHomeBindings = packageTargetLocalHomeBindings target
    , itemSelectionOriginalRoots = originalRoots
    }

certifiedContextBinders :: TargetCertificationContext -> Set.Set SymbolIdentity
certifiedContextBinders = targetBinderAvailability

certifiedOriginalReference :: TargetCertificationContext -> SymbolIdentity -> Maybe WorldOriginalReference
certifiedOriginalReference context identity = Map.lookup identity (targetOriginalReferences context)

-- Publication roots are real runtime binders, so every one must resolve to
-- the same certified group. Availability cannot silently narrow publication.
certifiedBinderInputClosure :: TargetCertificationContext -> Set.Set SymbolIdentity
  -> Either String (Set.Set (SymbolIdentity,Word64))
certifiedBinderInputClosure context roots = do
  witnesses <- forM (Set.toAscList roots) $ \identity -> do
    coordinate <- maybe (Left ("published runtime binder lacks its certified native owner: " ++ show identity)) Right
      (Map.lookup identity (targetBinderOwners context))
    certifiedGroupWitnesses context coordinate
  retainedInputClosure context (concat witnesses)

-- Reached prior HOME coordinates stay bound to the immediate predecessor's
-- exact witnesses, including the order of each group's direct package globals.
validatePriorHomeGroups :: TargetCertificationContext
  -> Map.Map PriorHomeGroup [SymbolIdentity] -> Either String ()
validatePriorHomeGroups context groups = forM_ (Map.toAscList groups) $ \((unit,name,version,ordinal),identities) -> do
  witnesses <- certifiedGroupWitnesses context (unit,name,version,ordinal)
  unless (identities == directPackageIdentities witnesses)
    (Left "prior HOME package identities differ from its certified group")

directPackageIdentities :: [GlobalWitness] -> [SymbolIdentity]
directPackageIdentities witnesses =
  [symbol | NativeInputRow symbol _ _ _ (PackageOwner _ _ _) <- witnesses]

data ProductOrigin
  = FreshProduct
  | CachedProduct !AdmittedSourceCandidate
  | DataCachedProduct
  | RetainedCoreProduct

renderProductOrigin :: ProductOrigin -> T.Text
renderProductOrigin FreshProduct = "fresh"
renderProductOrigin CachedProduct{} = "cached"
renderProductOrigin DataCachedProduct = "cached"
renderProductOrigin RetainedCoreProduct = "retained-core"

data Product = Product
  { productOrigin :: ProductOrigin
  , productUnit :: T.Text
  , productModule :: T.Text
  , productVersion :: Maybe T.Text
  , productSourceSha :: T.Text
  , productIfaceSha :: T.Text
  , productBytesSha :: T.Text
  , productEvidenceSha :: T.Text
  , productInterfaces :: [(T.Text, T.Text, T.Text)]
  , productGroups :: [ProductGroup]
  }

-- An emitted native group already has its inputs in wire order, including
-- the selected HOME edges. Only standalone DATA has to derive them here.
data ProductGroup = ProductGroup
  { productGroupOrdinal :: Word
  , productGroupBinders :: [SymbolIdentity]
  , productGroupInputs :: GroupInputs
  , productGroupSites :: Either String (Maybe BS.ByteString)
  }

data GroupInputs
  = EmittedInputs [Inventory.RecordedNativeInput]
  | CensusInputs AdmittedSourceCandidate
  | DataInputs [CandidateGlobal]

type BinderOwner = PriorHomeGroup
type PackageWitness = (T.Text, T.Text, FilePath, T.Text)

-- Keep one counterexample, rather than retaining or rendering whole inventories.
-- These causes are private to certification; the worker keeps its existing error
-- transport and renders the selected cause only when returning a refusal.
data OriginalInventoryRefusal
  = ConflictingInterfaceSeals (T.Text,T.Text) Int [T.Text]
  | PriorInterfaceSealConflict (T.Text,T.Text) T.Text T.Text
  | MissingEmittedGroup NativeKey.NativeGroupKey
  | MissingFreshSourceEvidence (T.Text,T.Text)
  | MissingFreshSignature (T.Text,T.Text) Word SymbolIdentity Word32 Int
  | DuplicateOriginalBinder SymbolIdentity BinderOwner BinderOwner
  | PriorBinderOwnerConflict SymbolIdentity BinderOwner BinderOwner
  | PriorOriginalReferenceConflict SymbolIdentity WorldOriginalReference WorldOriginalReference
  | OriginalBinderReferenceConflict SymbolIdentity BinderOwner WorldOriginalReference
  | PriorNativeOwnerConflict (T.Text,T.Text) (Maybe BinderOwner) (Maybe BinderOwner)

nativeOwnerConflicts :: Map.Map SymbolIdentity BinderOwner
  -> Map.Map SymbolIdentity WorldOriginalReference -> Map.Map SymbolIdentity BinderOwner
  -> Map.Map SymbolIdentity WorldOriginalReference -> [OriginalInventoryRefusal]
nativeOwnerConflicts current references prior priorReferences =
  [PriorBinderOwnerConflict binder expected observed
    | (binder,observed) <- Map.toAscList current
    , Just expected <- [Map.lookup binder prior], observed /= expected]
  ++ [PriorOriginalReferenceConflict binder expected observed
    | (binder,observed) <- Map.toAscList references
    , Just expected <- [Map.lookup binder priorReferences], observed /= expected]
  ++ [OriginalBinderReferenceConflict binder owner reference
    | (binder,owner) <- Map.toAscList (Map.union current prior)
    , Just reference <- [Map.lookup binder (Map.union references priorReferences)]]

renderOriginalInventoryRefusal :: OriginalInventoryRefusal -> String
renderOriginalInventoryRefusal refusal = limitInventoryDiagnostic inventoryDiagnosticCharacters $ case refusal of
  ConflictingInterfaceSeals owner count seals ->
    "conflicting original interface owner seals: owner=" ++ renderOwner owner
      ++ "; expected count=1; observed count=" ++ show count
      ++ "; first seals=[" ++ intercalate "," (map component (take 2 seals)) ++ "]"
  PriorInterfaceSealConflict owner expected observed ->
    "prior original interface owner seal changed: owner=" ++ renderOwner owner
      ++ "; expected=" ++ component expected ++ "; observed=" ++ component observed
  MissingEmittedGroup key -> "missing admitted emitted group: " ++ show key
  MissingFreshSourceEvidence owner ->
    "fresh original lacks ready source evidence: owner=" ++ renderOwner owner
  MissingFreshSignature owner ordinal binder index count ->
    "fresh original signature is out of range: owner=" ++ renderOwner owner
      ++ "; group=" ++ show ordinal ++ "; binder=" ++ renderBinder binder
      ++ "; signature=" ++ show index ++ "; signature count=" ++ show count
  DuplicateOriginalBinder binder first second ->
    "duplicate current original binder: binder=" ++ renderBinder binder
      ++ "; first=" ++ renderCoordinate first ++ "; second=" ++ renderCoordinate second
  PriorBinderOwnerConflict binder expected observed ->
    "prior original binder owner changed: binder=" ++ renderBinder binder
      ++ "; expected=" ++ renderCoordinate expected ++ "; observed=" ++ renderCoordinate observed
  PriorOriginalReferenceConflict binder expected observed ->
    "prior original reference changed: binder=" ++ renderBinder binder
      ++ "; expected=" ++ renderReference expected ++ "; observed=" ++ renderReference observed
  OriginalBinderReferenceConflict binder owner reference ->
    "current original binder collides with an original reference: binder=" ++ renderBinder binder
      ++ "; owner=" ++ renderCoordinate owner ++ "; reference=" ++ renderReference reference
  PriorNativeOwnerConflict owner expected observed ->
    "native original owner was already certified by a prior stage: owner=" ++ renderOwner owner
      ++ "; prior group=" ++ maybe "Nothing" renderCoordinate expected
      ++ "; current group=" ++ maybe "Nothing" renderCoordinate observed
  where
    component :: Show a => a -> String
    component = limitInventoryDiagnostic inventoryDiagnosticComponentCharacters . show
    renderOwner :: (T.Text,T.Text) -> String
    renderOwner (unit,name) = "(" ++ component unit ++ "," ++ component name ++ ")"
    renderCoordinate :: BinderOwner -> String
    renderCoordinate (unit,name,version,ordinal) =
      "(" ++ component unit ++ "," ++ component name
        ++ "," ++ maybe "Nothing" component version ++ "," ++ show ordinal ++ ")"
    renderBinder :: SymbolIdentity -> String
    renderBinder identity = "(" ++ component (symbolUnit identity)
      ++ "," ++ component (symbolModule identity)
      ++ "," ++ component (symbolNamespace identity)
      ++ "," ++ component (symbolOccurrence identity)
      ++ "," ++ maybe "Nothing" component (symbolRecordParent identity) ++ ")"
    renderReference :: WorldOriginalReference -> String
    renderReference reference =
      let ((interface,interfaceScope),(original,originalScope)) = worldOriginalReferenceBindings reference
      in "(" ++ renderOwner (worldOriginalReferenceOwner reference)
        ++ ",interface=" ++ renderBytes interface ++ ",interface scope=" ++ renderBytes interfaceScope
        ++ ",original=" ++ renderBytes original ++ ",original scope=" ++ renderBytes originalScope ++ ")"
    renderBytes :: BS.ByteString -> String
    renderBytes = limitInventoryDiagnostic inventoryDiagnosticComponentCharacters
      . concatMap (\byte -> (if byte < 16 then "0" else "") ++ showHex byte "") . BS.unpack

-- These are presentation budgets, never limits on valid owners or binders.
-- Per-component limits retain both sides of a comparison, including version and
-- ordinal after long authored names; the total bounds future renderer changes.
-- At most four UTF-8 bytes are emitted per retained character.
inventoryDiagnosticCharacters, inventoryDiagnosticComponentCharacters :: Int
inventoryDiagnosticCharacters = 4096
inventoryDiagnosticComponentCharacters = 128

limitInventoryDiagnostic :: Int -> String -> String
limitInventoryDiagnostic limit value = case splitAt limit value of
  (prefix,[]) -> prefix
  (prefix,_) -> take (limit - length marker) prefix ++ marker
  where marker = "..."

duplicateOriginalBinder :: [(SymbolIdentity,BinderOwner)] -> Maybe OriginalInventoryRefusal
duplicateOriginalBinder = visit Map.empty
  where
    visit _ [] = Nothing
    visit seen ((binder,owner):rest) = case Map.lookup binder seen of
      Just previous -> Just (DuplicateOriginalBinder binder previous owner)
      Nothing -> visit (Map.insert binder owner seen) rest

-- An owner has the witnessed binder already carried by its global. Coordinates
-- remain independent: a source group's owner need not be the binder's module.
data OwnerCoordinate
  = SourceCoordinate T.Text T.Text (Maybe T.Text)
  | PackageCoordinate T.Text T.Text T.Text
  | OriginalBindingCoordinate WorldOriginalReference
  deriving (Eq, Ord)

type WitnessOwner = WitnessOwnerFor WorldOriginalReference
type GlobalWitness = GlobalWitnessFor WorldOriginalReference

ownerCoordinate :: WitnessOwner -> Maybe OwnerCoordinate
ownerCoordinate (SourceOwner unit name version _) = Just (SourceCoordinate unit name version)
ownerCoordinate (PackageOwner unit name sha) = Just (PackageCoordinate unit name sha)
ownerCoordinate (RetainedOwner _) = Nothing
ownerCoordinate (OriginalBindingOwner reference) = Just (OriginalBindingCoordinate reference)

encodeCoordinate :: OwnerCoordinate -> Encoding
encodeCoordinate (SourceCoordinate unit name version) = array
  [encodeString "source", encodeString unit, encodeString name
  , maybe encodeNull encodeString version]
encodeCoordinate (PackageCoordinate unit name sha) = array
  [encodeString "package", encodeString unit, encodeString name, encodeString sha]
encodeCoordinate (OriginalBindingCoordinate reference) = encodeOriginalBinding reference

encodeOriginalBinding :: WorldOriginalReference -> Encoding
encodeOriginalBinding reference =
  let (unit,name) = worldOriginalReferenceOwner reference
      ((interface,interfaceScope),(original,originalScope)) = worldOriginalReferenceBindings reference
  in array [encodeString "original-binding",encodeString unit,encodeString name
    ,array [encodeBytes interface,encodeBytes interfaceScope]
    ,array [encodeBytes original,encodeBytes originalScope]]

encodeWitness :: Map.Map OwnerCoordinate Word -> GlobalWitness -> Encoding
encodeWitness coordinates (NativeInputRow identity rep signature evaluated owner) = array
  [encodeReceiptIdentity identity, encodeRep rep, maybe encodeNull encodeSignature signature
  , encodeBool (isGuaranteedEvaluated evaluated), encodeCompactOwner coordinates owner]

encodeCompactOwner :: Map.Map OwnerCoordinate Word -> WitnessOwner -> Encoding
encodeCompactOwner coordinates owner = case owner of
  SourceOwner unit name version ordinal -> array
    [encodeString "source", index (SourceCoordinate unit name version), encodeWord ordinal]
  RetainedOwner generation -> array [encodeString "retained", encodeWord64 generation]
  OriginalBindingOwner reference -> array [encodeWord 3,index (OriginalBindingCoordinate reference)]
  PackageOwner unit name sha -> array
    [encodeString "package", index (PackageCoordinate unit name sha)]
  where index coordinate = encodeWord (coordinates Map.! coordinate)

-- The producer's group inventory is only a suggestion. Rust compares every
-- emitted row with the original sidecar bytes before admitting any product.
encodeCertifiedProducts
  :: HscEnv -> WorkerExecutionSource -> Map.Map ModuleName ModIface -> FinalizedModuleArtifacts -> [ModuleCandidate] -> Maybe ExactScope
  -> [(T.Text, T.Text, BS.ByteString, [ProjectedGroup])]
  -> [(String, WireProgram)]
  -> DependencyEvidence -> BS.ByteString -> BS.ByteString
  -> IO (Either String BS.ByteString)
encodeCertifiedProducts env sourceRecipe interfaces finalized cached exact fresh targets evidence productBytes evidenceBytes =
  case reconcileOriginalProducts exact
      [(T.unpack unit,T.unpack name,map originalGroupFromProjected groups) | (unit,name,_,groups) <- fresh] of
    Left reason -> pure (Left reason)
    Right reconciled -> encodeDataProducts reconciled
  where
    encodeDataProducts reconciled =
      let targetNames = map (T.pack . fst) targets
          -- This DATA-only path owns no package code occurrences. Its actual targets
          -- still belong to the stage; PackageOwner witnesses must find a real link.
          packageIndex
            | Set.size (Set.fromList targetNames) /= length targetNames =
                Left "package projections repeat a target"
            | otherwise = issuePackageLinkIndex []
                (Map.fromList [(target,Map.empty) | target <- targetNames])
                (Map.fromList [(target,[]) | target <- targetNames])
                Map.empty Set.empty Map.empty Map.empty []
      in case packageIndex of
        Left reason -> pure (Left reason)
        Right issued -> do
          candidates <- forM cached $ \candidate -> do
            packages <- captureCandidatePackageEvidence candidate
            pure ((\roots -> (candidate,roots)) <$> packages)
          case sequence candidates of
            Left reason -> pure (Left reason)
            Right captured -> fmap (fmap (\(bytes,_,(),_) -> bytes)) $
              encodeCertifiedOriginalProductsWithCapture Nothing mempty Nothing Nothing Nothing Map.empty issued Map.empty OrdinaryProductFacts Map.empty Map.empty Map.empty reconciled env sourceRecipe
                interfaces finalized exact targets (DataOnlyTargets captured fresh) evidence (captureArtifactBytes productBytes) evidenceBytes

-- Prior facts come from this same issuer's completed stage. They add imported
-- group coordinates and retained type seals, never newly emitted module rows.
-- Only the World issuer can identify the actual target and assign stable
-- module versions to a dependency-closed subset of its completed output.
type SupportIssuer = (Maybe ExactInputOwner, (T.Text,T.Text), BS.ByteString,
  BS.ByteString -> BS.ByteString -> [((T.Text,T.Text),T.Text)] -> Map.Map (T.Text,T.Text) T.Text)

encodeCertifiedOriginalProductsWithPrior
  :: Maybe SupportIssuer -> FileOffer -> FilePath -> Maybe TargetCertificationContext -> Maybe OriginalInterfaceArtifacts
  -> Map.Map (T.Text,T.Text) (FilePath,ArtifactBytes)
  -> PackageLinkIndex
  -> Map.Map SymbolIdentity WorldOriginalReference -> CertifiedProductKind
  -> Map.Map (T.Text,T.Text,Word) [Effect.YieldSite]
  -> Map.Map (String,String) CanonicalInterfaceProof
  -> Map.Map (T.Text,T.Text) (T.Text,T.Text,T.Text,T.Text)
  -> ReconciledOriginalProducts
  -> HscEnv -> WorkerExecutionSource -> Map.Map ModuleName ModIface -> FinalizedModuleArtifacts -> [AdmittedSourceCandidate] -> Maybe ExactScope
  -> Maybe Inventory.StageNativeInventory
  -> [(String, WireProgram)] -> [PreparedPackageTarget]
  -> DependencyEvidence -> ArtifactBytes -> BS.ByteString
  -> IO (Either String (BS.ByteString, Map.Map (String,String) String, TargetCertificationContext, [(FilePath,DeliveredArtifact)]))
encodeCertifiedOriginalProductsWithPrior issuer offered outDir prior originalInterfaces capturedPackages packageLinks currentReferences kind typedMetadata retained emittedSeals reconciled env sourceRecipe interfaces finalized cached exact inventory targets validationTargets =
  encodeCertifiedOriginalProductsWithCapture issuer offered (Just outDir) prior originalInterfaces capturedPackages packageLinks currentReferences kind typedMetadata retained emittedSeals reconciled env sourceRecipe interfaces finalized exact targets (NativeTargets cached validationTargets inventory)

-- Only the standalone DATA wrapper can select this mode. Native certification
-- always retains the opaque final package targets, independent of output paths.
data TargetValidation result where
  DataOnlyTargets :: [(ModuleCandidate,PackageImportEvidence)]
    -> [(T.Text,T.Text,BS.ByteString,[ProjectedGroup])] -> TargetValidation ()
  NativeTargets :: [AdmittedSourceCandidate] -> [PreparedPackageTarget]
    -> Maybe Inventory.StageNativeInventory -> TargetValidation TargetCertificationContext

encodeCertifiedOriginalProductsWithCapture
  :: forall result. Maybe SupportIssuer -> FileOffer -> Maybe FilePath -> Maybe TargetCertificationContext -> Maybe OriginalInterfaceArtifacts
  -> Map.Map (T.Text,T.Text) (FilePath,ArtifactBytes)
  -> PackageLinkIndex
  -> Map.Map SymbolIdentity WorldOriginalReference -> CertifiedProductKind
  -> Map.Map (T.Text,T.Text,Word) [Effect.YieldSite]
  -> Map.Map (String,String) CanonicalInterfaceProof
  -> Map.Map (T.Text,T.Text) (T.Text,T.Text,T.Text,T.Text)
  -> ReconciledOriginalProducts
  -> HscEnv -> WorkerExecutionSource -> Map.Map ModuleName ModIface -> FinalizedModuleArtifacts -> Maybe ExactScope
  -> [(String, WireProgram)] -> TargetValidation result
  -> DependencyEvidence -> ArtifactBytes -> BS.ByteString
  -> IO (Either String (BS.ByteString, Map.Map (String,String) String, result, [(FilePath,DeliveredArtifact)]))
encodeCertifiedOriginalProductsWithCapture issuer offered outputRoot prior originalInterfaces capturedPackages packageLinks currentReferences kind typedMetadata retained stageSeals reconciled env sourceRecipe interfaces finalized exact targets validation evidence productBody evidenceBytes = do
  let withTypedSites = case validation of
        DataOnlyTargets _ _ -> False
        NativeTargets _ _ _ -> True
      fresh :: [(Maybe Inventory.StageNativeInventory,(T.Text,T.Text,T.Text,[ProjectedGroup]))]
      fresh = case validation of
        DataOnlyTargets _ projected -> [(Nothing,(unit,name,digest iface,groups)) | (unit,name,iface,groups) <- projected]
        NativeTargets _ _ stage ->
          [(Just inventory,(unit,name,NativeKey.sha256HexText (Inventory.emittedInterfaceSeal
            (Inventory.emittedModuleSeals emitted)),groups))
          | inventory <- maybe [] pure stage, emitted <- Inventory.inventoryEmittedModules inventory
          , let (unit,name,_,groups) = moduleProductInput (Inventory.emittedModuleEncoding emitted)]
      validationTargets = case validation of
        DataOnlyTargets _ _ -> []
        NativeTargets _ retainedTargets _ -> retainedTargets
      cachedInputs = case validation of
        DataOnlyTargets captured _ -> [(DataCachedProduct,candidate,packages) | (candidate,packages) <- captured]
        NativeTargets admissions _ _ -> [(CachedProduct admission,admittedCandidateOriginal admission,
            admittedCandidateRoots admission) | admission <- admissions]
      cachedWithPackages = [(candidate,packages) | (_,candidate,packages) <- cachedInputs]
  packageRef <- newIORef []
  timing <- readTimingEnabled
  (resolveWitness, resolutionCounts) <- newPackageWitnessResolver timing env
  let resolvePackage identity = case Map.lookup (symbolUnit identity,symbolModule identity) capturedPackages of
        Just (path,body) -> pure (Right (PackageImportRoot
          (T.unpack (symbolUnit identity)) (T.unpack (symbolModule identity)) path (artifactSha256 body)))
        Nothing -> resolveWitness identity
  let cached = map fst cachedWithPackages
      freshEvidenceSha = digest evidenceBytes
      freshProductSha = T.pack (artifactSha256 productBody)
      freshProductResults =
        [ do
            let owner = (unit,name)
                original = Map.lookup (T.unpack unit,T.unpack name) retained
            sourceSha <- case original of
              Nothing -> maybe (Left (MissingFreshSourceEvidence owner)) Right
                (readyNativeProductSourceSha256 evidence (T.unpack unit) (T.unpack name))
              Just proof -> Right (T.pack (canonicalSourceSha256 proof))
            groups <- traverse (freshGroup inventory typedMetadata owner) projected
            pure Product
              { productOrigin = maybe FreshProduct (const RetainedCoreProduct) original, productUnit = unit, productModule = name
              , productVersion = Nothing, productSourceSha = sourceSha
              , productIfaceSha = ifaceSha
              , productBytesSha = freshProductSha
              , productEvidenceSha = maybe freshEvidenceSha (T.pack . canonicalCertificateSha256) original
              , productInterfaces = []
              , productGroups = groups
              }
        | (inventory,(unit, name, ifaceSha, projected)) <- fresh ]
      freshProducts = [product | Right product <- freshProductResults]
      cachedProducts =
        [ Product
          { productOrigin = origin
          , productUnit = T.pack (candidateUnit candidate)
          , productModule = T.pack (candidateModule candidate)
          , productVersion = Just (T.pack (candidateModuleVersion candidate))
          , productSourceSha = T.pack (candidateSourceSha256 candidate)
          , productIfaceSha = T.pack (candidateInterfaceSha256 candidate)
          , productBytesSha = T.pack (candidateProductSha256 candidate)
          , productEvidenceSha = T.pack (candidateEvidenceSha256 candidate)
          , productInterfaces = []
          , productGroups =
              [case origin of
                CachedProduct admission -> ProductGroup ordinal (candidateGroupBinders group)
                  (CensusInputs admission) (Right (Native.nativeCensusGroupSiteMetadata
                    (admittedCandidateNativeCensus admission) ordinal))
                _ -> ProductGroup ordinal (candidateGroupBinders group)
                  (DataInputs (candidateGroupGlobals group)) (Right Nothing)
              | group <- candidateGroups candidate, let ordinal = candidateGroupOrdinal group]
          } | (origin,candidate,_) <- cachedInputs ]
      unsealedProducts = freshProducts ++ cachedProducts
      interfaceSeals = Map.fromListWith Set.union
        ([(owner,Set.singleton sha) | (owner,sha) <- finalizedInterfaceSeals finalized]
        ++ [( (productUnit product, productModule product), Set.singleton (productIfaceSha product))
          | product <- unsealedProducts]
        ++ [((T.pack (exactUnit iface), T.pack (exactModule iface)), Set.singleton (T.pack (exactSha256 iface)))
           | scope <- maybe [] pure exact, (iface, _, _) <- scopeInterfaces scope]
        ++ [((T.pack (exactUnit iface), T.pack (exactModule iface)), Set.singleton (T.pack (exactSha256 iface)))
           | scope <- maybe [] pure exact, iface <- scopeValueInterfaces scope])
      previousSeals = maybe Map.empty targetInterfaceSeals prior
      selectedSeals key = case Map.lookup key interfaceSeals of
        Just seals -> Just seals
        Nothing -> Set.singleton <$> Map.lookup key previousSeals
  sealedProducts <- forM unsealedProducts $ \product -> do
    let owner = mkModule (stringToUnit (T.unpack (productUnit product))) (mkModuleName (T.unpack (productModule product)))
    selected <- case Map.lookup (moduleName owner) interfaces of
      Just iface | mi_module iface == owner -> pure (Right iface)
      _ -> fmap (either (const (Left "original interface usage inventory unavailable")) Right)
        (if toUnitId (moduleUnit owner) `Set.member` hsc_all_home_unit_ids env
          then readHomeInterface env owner
          else fmap (fmap fst) (readPackageInterface env owner))
    retainedSeals <- case selected of
      Left _ -> pure Map.empty
      Right iface -> fmap Map.fromList $ forM (homeInterfaceUsageOwners env iface) $ \(unit,name) -> do
        sha <- case originalInterfaces of
          Nothing -> pure Nothing
          Just artifacts -> originalInterfaceSha256 artifacts
            (mkModule (stringToUnit unit) (mkModuleName name))
        pure ((T.pack unit,T.pack name),T.pack <$> sha)
    pure $ do
      iface <- selected
      requirements <- forM (homeInterfaceUsageOwners env iface) $ \(unit, name) ->
        case selectedSeals (T.pack unit, T.pack name) of
          Just seals | [sha] <- Set.toAscList seals -> do
            case Map.lookup (T.pack unit,T.pack name) retainedSeals of
              Just (Just actual) | actual /= sha -> Left "captured original interface differs from its prior sealed owner"
              _ -> Right ()
            Right (T.pack unit, T.pack name, sha)
          Nothing | Just (Just sha) <- Map.lookup (T.pack unit,T.pack name) retainedSeals ->
            Right (T.pack unit,T.pack name,sha)
          missingSeals -> Left ("original interface usage leaves the exact sealed owner closure: "
            ++ show (productUnit product, productModule product)
            ++ " requires " ++ show (unit,name)
            ++ "; selected seals=" ++ show (maybe [] Set.toAscList missingSeals))
      Right product { productInterfaces = requirements }
  let products = [product | Right product <- sealedProducts]
      nativeObservations = fmap concat $ forM (maybe [] pure exact) $ \scope -> do
        observations <- scopeAvailableNativeGroupObservations scope
        forM_ observations $ \(product,_) -> unless
          (product `elem` unrecoveredExactProducts reconciled)
          (Left "native census observation leaves its reconciled exact product admission")
        forM [(product,group) | (product,groups) <- observations, group <- groups] $ \(product,group) -> do
          globals <- forM (zip [0..] (Native.nativeGroupGlobals group)) $ \(index,global) ->
            nativeGlobalWitness scope (originalCarrier product) (Native.nativeGroupOrdinal group) index global
          pure (product,(T.pack (originalUnit product), T.pack (originalModule product),
             Just (T.pack (originalVersion product)), Native.nativeGroupOrdinal group),
            Native.nativeGroupBinders group, globals)
      nativeObservationRows = either (const []) id nativeObservations
      admittedBinders =
        [ (binder, (T.pack (originalUnit product), T.pack (originalModule product),
                    Just (T.pack (originalVersion product)), originalOrdinal group))
        | product <- unrecoveredExactProducts reconciled
        , group <- originalGroups product, binder <- originalBinders group ]
      binders = admittedBinders ++
        [ (binder, (productUnit product, productModule product,
                    productVersion product, productGroupOrdinal group))
        | product <- products, group <- productGroups product
        , binder <- productGroupBinders group ]
      freshOwnerMap = Map.fromList binders
      previousReferences = maybe Map.empty targetOriginalReferences prior
      originalReferences = Map.union currentReferences previousReferences
      priorOwners = maybe Map.empty targetBinderOwners prior
      ownerMap = Map.union freshOwnerMap priorOwners
      emittedOwners = Set.fromList [(productUnit product,productModule product) | product <- freshProducts]
      nativeOwners = Set.fromList [(productUnit product,productModule product) | product <- products]
      homeModules = Set.union (maybe Set.empty targetHomeModules prior) $ Set.fromList (
        [ (T.pack (dependencyModuleUnit node), T.pack (dependencyModuleName node))
        | node <- dependencyModules evidence, not (dependencyModuleBoot node) ]
        ++ [(T.pack (exactUnit iface), T.pack (exactModule iface))
           | scope <- maybe [] pure exact, (iface, _, _) <- scopeInterfaces scope]
        ++ [(T.pack (exactUnit iface), T.pack (exactModule iface))
           | scope <- maybe [] pure exact, iface <- scopeValueInterfaces scope])
      allGlobals =
        [ (product, group) | product <- products, group <- productGroups product ]
      inventoryRefusals =
        [ConflictingInterfaceSeals owner (Set.size seals) (take 2 (Set.toAscList seals))
        | (owner,seals) <- Map.toAscList interfaceSeals
        , Set.size seals /= 1]
        ++ [PriorInterfaceSealConflict owner expected observed
           | (owner,seals) <- Map.toAscList interfaceSeals
           , Just expected <- [Map.lookup owner previousSeals]
           , observed : _ <- [Set.toAscList (Set.delete expected seals)]]
        ++ [reason | Left reason <- freshProductResults]
        ++ [reason | length binders /= Map.size freshOwnerMap
           , Just reason <- [duplicateOriginalBinder binders]]
        ++ nativeOwnerConflicts freshOwnerMap currentReferences priorOwners previousReferences
        ++ [PriorNativeOwnerConflict owner
              (find (\(unit,name,_,_) -> (unit,name) == owner)
                (Map.keys (maybe Map.empty (certifiedNativeGroups . targetNativeStore) prior)))
              (case productGroups product of
                group : _ -> Just (productUnit product,productModule product,
                  productVersion product,productGroupOrdinal group)
                [] -> Nothing)
           | product <- products
           , let owner = (productUnit product,productModule product)
           , owner `Set.member` maybe Set.empty targetNativeOwners prior]
  case [reason | Left reason <- sealedProducts]
      ++ [reason | Left reason <- [nativeObservations]]
      ++ ["native census binder disagrees with its admitted exact coordinate: " ++ show (binder,coordinate)
         | (_,coordinate,groupBinders,_) <- nativeObservationRows, binder <- groupBinders
         , Map.lookup binder freshOwnerMap /= Just coordinate]
      ++ map renderOriginalInventoryRefusal inventoryRefusals of
    reason : _ -> pure (Left reason)
    [] -> do
      modules <- forM allGlobals $ \(product, group) -> do
        globals <- case productGroupInputs group of
          CensusInputs admission -> case candidateCensusGroup admission (productGroupOrdinal group) of
            Left reason -> pure (Left reason)
            Right observed -> fmap sequence $ forM (Native.nativeGroupGlobals observed) $
              certifyCandidateGlobalWitness resolvePackage packageRef
          EmittedInputs rows -> fmap sequence $ forM rows $
            certifyEmittedInput env resolvePackage packageRef originalReferences ownerMap homeModules emittedOwners
          DataInputs inputs -> fmap sequence $ forM inputs $ \global ->
            encodeGlobalWitness env resolvePackage packageRef originalReferences ownerMap homeModules
              (candidateGlobalIdentity global)
              (candidateGlobalRep global)
              (candidateGlobalSignature global)
              (candidateGlobalEvaluated global)
              (fromIntegral <$> candidateGlobalGeneration global)
        pure (product, group, globals)
      targetRows <- forM targets $ \(target, program) -> do
        globals <- forM (programGlobals program) $ \global ->
          encodeGlobalWitness env resolvePackage packageRef originalReferences ownerMap homeModules
            (globalIdentity global) (globalRep global)
            (globalEntrySignature global >>= \(SignatureId index) ->
              at (programSignatures program) (fromIntegral index))
            (globalRequiredEvaluated global) (globalRequiredGeneration global)
        pure (target, sequence globals)
      -- Validation-only segment targets must not add observations to the wire
      -- package table or interned witness rows.
      validationPackageRef <- newIORef []
      validationRows <- forM validationTargets $ \target -> do
        let program = packageTargetProgram target
        globals <- forM (programGlobals program) $ \global ->
          encodeGlobalWitness env resolvePackage validationPackageRef originalReferences ownerMap homeModules
            (globalIdentity global) (globalRep global)
            (globalEntrySignature global >>= \(SignatureId index) ->
              at (programSignatures program) (fromIntegral index))
            (globalRequiredEvaluated global) (globalRequiredGeneration global)
        pure (target, sequence globals)
      certifyLocalPackageExports env resolvePackage packageRef (map snd targets)
      observedPackages <- readIORef packageRef
      -- Canonical sidecars also own direct TYPE-only and reexport-facade
      -- imports. They need byte custody even when native groups never name
      -- them. Keep their sealed origin paths in the sidecar itself.
      retainedPackages <- forM (Map.elems retained) $ \proof -> do
        let (iface,path,seal) = canonicalInterfaceInput proof
        body <- canonicalProofOriginalBody proof path seal
        pure (decodeCapturedPackageImports iface (artifactBytes body))
      let sidecarPackages = map localFinalizedPackageEvidence
            (Map.elems (finalizedLocalAdmissions finalized))
            ++ [packages | Right packages <- retainedPackages]
            ++ map snd cachedWithPackages
          selectedPackages = observedPackages ++
            [(unit,name,path,T.pack (artifactSha256 body))
            | ((unit,name),(path,body)) <- Map.toAscList capturedPackages]
            ++ [(T.pack (packageUnit root),T.pack (packageModule root)
                ,packagePath root,T.pack (packageSha256 root))
               | packages <- sidecarPackages, root <- packageInterfaces packages]
      owned <- case outputRoot of
        Nothing -> pure (Right (selectedPackages,[]))
        Just root -> fmap (fmap (\(captures,writes) ->
          ([(unit,name,path,T.pack (artifactSha256 body))
            | ((unit,name),(path,body)) <- Map.toAscList captures],writes))) $
          captureSelectedPackageWitnesses offered root capturedPackages selectedPackages
      let (packageWitnesses,packageInterfaceWrites) = either (const ([],[])) id owned
          packages = Map.fromListWith Set.union
            [ ((unit, name), Set.singleton (path, sha))
            | (unit, name, path, sha) <- packageWitnesses ]
      (requests, resolutions, loads, catalogs) <- resolutionCounts
      let references = Map.fromListWith (+)
            [((path, sha), 1) | (_, _, path, sha) <- packageWitnesses]
      validated <- case outputRoot of
        -- Production custody was checked against the actual token at capture.
        -- The DATA encoder retains its independent path validation boundary.
        Just _ -> pure []
        Nothing -> forM (Map.toAscList references) $ \((path, sha), count) -> do
          readBack <- try (BS.readFile path) :: IO (Either IOException BS.ByteString)
          pure $ case readBack of
            Left _ -> (False, 0, 0)
            Right bytes -> let size = fromIntegral (BS.length bytes)
              in (digest bytes == sha, size, size * count)
      let packagesValid = and [valid | (valid, _, _) <- validated]
      emitCount timing "certified_admitted_inputs"
        (sum [fromIntegral (length witnesses) | (_,group,Right witnesses) <- modules
          , EmittedInputs _ <- [productGroupInputs group]])
      emitCount timing "certified_package_global_requests" requests
      emitCount timing "certified_package_global_resolutions" resolutions
      emitCount timing "certified_package_owner_loads" loads
      emitCount timing "certified_package_catalog_builds" catalogs
      emitCount timing "certified_package_owner_revalidations" (fromIntegral (Map.size references))
      emitCount timing "certified_package_revalidation_bytes" (sum [size | (_, size, _) <- validated])
      emitCount timing "certified_package_reference_bytes" (sum [size | (_, _, size) <- validated])
      emitCount timing "certified_package_captured_interface_bytes"
        (sum [fromIntegral (artifactLength (deliveredBody output)) | (_,output) <- packageInterfaceWrites])
      let failures = [reason | (_,group,_) <- modules, Left reason <- [productGroupSites group]]
            ++ either (:[]) (const []) owned
            ++ [reason | Left reason <- retainedPackages]
            ++ [errorText | (_, _, Left errorText) <- modules]
            ++ [errorText | (_, Left errorText) <- targetRows]
            ++ [errorText | (_, Left errorText) <- validationRows]
            ++ ["package interface changed during certification" | not packagesValid]
            ++ ["package owner selected more than one interface" |
                any ((/= 1) . Set.size) (Map.elems packages)]
      case failures of
        first : _ -> pure (Left first)
        [] -> do
          let targetRowsReady =
                [(target, witnesses) | (target, Right witnesses) <- targetRows]
          targetRootsFromWitnesses <- Map.fromList <$> forM targetRowsReady (\(target,witnesses) -> do
            roots <- forM
              [identity | NativeInputRow identity _ _ _ (PackageOwner _ _ _) <- witnesses]
              (\identity -> maybe
                (fail ("target package import lacks its occurrence: " ++ show identity))
                pure
                (Map.lookup identity
                  (Map.findWithDefault Map.empty (T.pack target)
                    (packageLinkIndexTargetOwners packageLinks))))
            pure (T.pack target, roots))
          case kind of
            OrdinaryProductFacts -> either fail pure
              (validatePackageTargetRoots
                (packageLinkIndexTargetRoots packageLinks)
                targetRootsFromWitnesses)
            SegmentOriginalFacts -> pure ()
          let moduleRows =
                [(product, group, witnesses)
                | (product, group, Right witnesses) <- modules]
              key product = (productUnit product,productModule product)
              freshOnly product = case productOrigin product of
                FreshProduct -> True
                _ -> False
              closed owners (NativeInputRow _ _ _ _ selected) = case selected of
                SourceOwner unit name Nothing _ -> Set.member (unit,name) owners
                PackageOwner{} -> True
                _ -> False
              -- The target remains last in manifest order. A graph with a
              -- retained capture or an edge back to the target stays inline.
              split = case (issuer,kind,reverse products) of
                (Just (cache,target,producer,versions),SegmentOriginalFacts,lastProduct:rest)
                  | key lastProduct == target, not (null rest), all freshOnly products
                  , null targets, let owners = Set.fromList (map key rest)
                  , all (all (closed owners)) [ws | (p,_,ws) <- moduleRows, key p /= target] ->
                      Just (cache,producer,versions,reverse rest,[lastProduct])
                _ -> Nothing
              moduleRowsWithMetadata =
                [(key product, [(productGroupOrdinal group,references,metadata)])
                | (product,group,references) <- moduleRows, Right metadata <- [productGroupSites group]]
              byModule = Map.map reverse (Map.fromListWith (++) moduleRowsWithMetadata)
              rows product = Map.findWithDefault [] (key product) byModule
              dictionary selected extra =
                let witnesses = Set.fromList ([w | p <- selected, (_,ws,_) <- rows p, w <- ws] ++ extra)
                    globals = Set.toAscList witnesses
                    coords = Set.toAscList (Set.fromList
                      [coordinate | NativeInputRow _ _ _ _ owner <- globals
                      , Just coordinate <- [ownerCoordinate owner]])
                    indices = Map.fromDistinctAscList (zip coords [0 ..])
                    ref witness = encodeWord (fromIntegral (Set.findIndex witness witnesses))
                in (ref,list (encodeWitness indices) globals,list encodeCoordinate coords)
              encodeRows isSupport ref selected = list id
                [encodeModule isSupport withTypedSites p
                   [(n,map ref ws,m) | (n,ws,m) <- rows p] | p <- selected]
          (inline,emittedSeals,additional,writes) <- case (outputRoot,split) of
            (Just root,Just (cache,producer,versions,support,delta)) -> do
              let (ref,globals,coords) = dictionary support []
                  content = captureArtifactBytes (toStrictByteString (array [encodeRows True ref support,globals,coords]))
                  derived = versions producer (artifactDigestBytes content) [(key p,productSourceSha p) | p <- support]
              facts <- forM support $ \p -> do
                (_,iface,native,packagesSha) <- maybe (fail "missing World support seals") pure (Map.lookup (key p) stageSeals)
                unless (iface == productIfaceSha p) (fail "World support interface differs from admitted seal")
                pure ((productUnit p,productModule p,productSourceSha p,iface,productInterfaces p),
                  (native,packagesSha),rows p)
              (hit,(body,stable)) <- reuseSupportEncoding cache (producer,facts) (content,derived)
              let name = root </> (artifactSha256 body ++ ".support.cbor")
                  seals = Map.mapWithKey (\owner (v,i,n,k) -> (Map.findWithDefault v owner stable,i,n,k)) stageSeals
              unless (Map.keysSet stable == Set.fromList (map key support) && all (not . T.null) stable)
                (fail "incomplete World support versions")
              delivery <- deliverArtifact offered body (BS.writeFile name (artifactBytes body))
              emitCount timing "world_support_groups_reused" (if hit then fromIntegral (sum (map (length . rows) support)) else 0)
              pure (delta,seals,[array [encodeBytes (artifactDigestBytes body),encodeWord64 (fromIntegral (artifactLength body))]],[(name,delivery)])
            _ -> pure (products,stageSeals,[],[])
          let (encodeReference,encodedGlobals,encodedCoordinates) = dictionary inline (concatMap snd targetRowsReady)
              encodedModules = encodeRows False encodeReference inline
              encodedTargets =
                [ array [encodeString (T.pack target), list encodeReference witnesses]
                | (target, witnesses) <- targetRowsReady ]
              encodedPackages =
                [ array [encodeString unit, encodeString name
                  , encodeString (T.pack path), encodeString sha]
                | ((unit, name), options) <- Map.toList packages
                , (path, sha) <- Set.toList options ]
              homeProductKeys = Set.fromList
                [ (productUnit product, productModule product, Nothing, productGroupOrdinal group)
                | (product, group, _) <- moduleRows ]
                `Set.union` Set.fromList
                [ (T.pack (candidateUnit candidate),T.pack (candidateModule candidate),
                    Nothing,candidateGroupOrdinal group)
                | candidate <- cached
                , group <- candidateGroups candidate ]
                `Set.union` Set.fromList
                [ (T.pack (originalUnit product),T.pack (originalModule product),Nothing,originalOrdinal group)
                | product <- unrecoveredExactProducts reconciled
                , group <- originalGroups product ]
              expectedHomeRoots = packageLinkIndexExpectedHomeRoots packageLinks
              expectedProductCoordinates = Set.fromList
                [coordinate | (_,coordinate) <- Set.toList expectedHomeRoots]
              -- Each demanded target HOME group carries its issued package
              -- roots, whether its native product rows are current or cached.
              homeRoots = Map.restrictKeys
                (packageLinkIndexHomeRoots packageLinks) expectedHomeRoots
              targetRoots = case kind of
                OrdinaryProductFacts -> packageLinkIndexTargetRoots packageLinks
                SegmentOriginalFacts -> packageLinkIndexTargetRoots packageLinks
              encodedPackageLinks = encodePackageLinks
                (PackageLinks
                  (packageLinkIndexStageId packageLinks)
                  (packageLinkIndexOccurrences packageLinks)
                  targetRoots
                  homeRoots
                  (packageLinkIndexOriginalRoots packageLinks)
                  (packageLinkIndexProducts packageLinks))
              originalFields =
                [encodedModules, list id encodedPackages
                ,encodedGlobals
                ,encodeFinalizedModuleArtifacts finalized,encodeWorkerExecutionSource sourceRecipe
                ,encodedCoordinates]
                -- Finite receipts also carry the product table outside the
                -- links. A live World stage uses the stage table once.
                ++ [list (\(path,seal) -> array [encodeString (T.pack path),encodeBytes seal])
                      (packageLinkIndexProducts packageLinks) | null additional]
              payload = case kind of
                OrdinaryProductFacts -> array (encodeString "ordinary" :
                  encodedModules : list id encodedTargets : drop 1 originalFields ++ [encodedPackageLinks])
                SegmentOriginalFacts -> array (encodeString "segment-originals-manifest"
                  : encodeBytes (artifactDigestBytes productBody) : originalFields ++ [encodedPackageLinks] ++ additional)
              certificateBytes = toStrictByteString $
                array [encodeString "TPCERT",encodeWord (if not (null additional) then 16 else if withTypedSites then 14 else 13),payload]
              priorPackages = maybe Map.empty targetModulePackages prior
              currentPackages = Map.map Set.findMin packages
              packageConflicts = Map.intersectionWith (\(_,left) (_,right) -> left /= right) currentPackages priorPackages
              borrowedSeals = Map.fromList
                [( (unit,name),sha) | product <- products, (unit,name,sha) <- productInterfaces product]
              makeContext completeGroups sourceSeals = TargetCertificationContext
                (CertifiedStageNativeStore ownerMap completeGroups originalReferences sourceSeals
                  (Set.union nativeOwners (maybe Set.empty targetNativeOwners prior)))
                homeModules
                (Map.union currentPackages priorPackages)
                (Set.union (maybe Set.empty targetHeldPackagePaths prior)
                  (Set.fromList [path | (path,delivery) <- packageInterfaceWrites, deliveredByHost delivery]))
                (Set.unions [Map.keysSet originalReferences,Set.fromList (map fst binders),maybe Set.empty targetBinderAvailability prior])
                (Map.union borrowedSeals (Map.union (Map.map Set.findMin interfaceSeals) previousSeals))
                packageLinks
          pure $ do
            sourceSeals <- renderNativeSourceSealResult $ admittedNativeSourceSeals exact cached
              >>= mergeNativeSourceSeals (maybe Map.empty targetNativeSourceSeals prior)
            forM_ (Map.elems emittedSeals) $ \(version,_,_,_) ->
              unless (T.null version) $
                either (Left . show) (const (Right ())) (NativeKey.parseSha256Hex version)
            versions <- retainedNativeVersions outputRoot sourceSeals emittedSeals packages products moduleRows
            finalizedSeals <- renderNativeSourceSealResult (finalizeNativeSourceSeals sourceSeals emittedSeals versions)
            let observedRows =
                  [((productUnit product,productModule product,productVersion product,productGroupOrdinal group),
                    CertifiedGroup (productGroupBinders group) witnesses)
                  | (product,group,witnesses) <- moduleRows]
            unless (Set.size (Set.fromList (map fst observedRows)) == length observedRows)
              (Left "duplicate certified native group coordinate")
            -- DATA framing has witness observations but no native byte custody.
            -- Only the native mode can issue the backed continuation context.
            context <- (case validation of
              DataOnlyTargets _ _ -> do
                unless (Map.null originalReferences && null (packageLinkIndexOccurrences packageLinks)
                    && Map.null (packageLinkIndexOriginalRoots packageLinks)
                    && maybe True (const False) prior)
                  (Left "DATA-only certification received native Original or package authority")
                groups <- foldM (\known (coordinate,group) ->
                    mergeCertifiedGroupObservations known (Map.singleton coordinate group)) Map.empty
                  (observedRows ++ [(coordinate,CertifiedGroup binders witnesses)
                    | (_,coordinate,binders,witnesses) <- nativeObservationRows])
                forM_ targetRowsReady $ \(name,witnesses) ->
                  validateTargetOriginalUsesUsing (T.pack name) ownerMap (`Map.lookup` groups) Set.empty witnesses Set.empty
              NativeTargets admissions _ _ -> do
                currentRecords <- forM moduleRows $ \(product,group,witnesses) -> do
                  let unit = productUnit product
                      name = productModule product
                      coordinate = (unit,name,productVersion product,productGroupOrdinal group)
                      evidence = CertifiedGroup (productGroupBinders group) witnesses
                  (actualVersion,iface,native) <- case productOrigin product of
                    CachedProduct _ -> case productVersion product of
                      Nothing -> Left "cached certified group lost its actual native version"
                      Just version -> Right (Just version,productIfaceSha product,productBytesSha product)
                    DataCachedProduct -> Left "DATA candidate reached native certification"
                    _ -> case Map.lookup (unit,name) emittedSeals of
                      Nothing -> Left ("emitted certified group lacks its admitted byte seals: " ++ show coordinate)
                      Just (provisional,iface,native,_) ->
                        let version = maybe provisional T.pack (Map.lookup (T.unpack unit,T.unpack name) versions)
                        in Right (if T.null version then Nothing else Just version,iface,native)
                  record <- certifiedNativeGroup coordinate actualVersion iface native evidence
                  Right (coordinate,record)
                exactRecords <- forM nativeObservationRows $ \(product,coordinate,binders,witnesses) -> do
                  record <- certifiedNativeGroup coordinate (Just (T.pack (originalVersion product)))
                    (T.pack (originalIfaceSha256 product)) (T.pack (originalProductSha256 product))
                    (CertifiedGroup binders witnesses)
                  Right (coordinate,record)
                historical <- concat <$> traverse historicalNativeRecords (maybe [] pure exact)
                currentGroups <- foldM (\groups (coordinate,record) ->
                    mergeCertifiedNativeGroups groups (Map.singleton coordinate record)) Map.empty (currentRecords ++ exactRecords ++ historical)
                completeGroups <- mergeCertifiedNativeGroups currentGroups
                  (maybe Map.empty (certifiedNativeGroups . targetNativeStore) prior)
                let context = makeContext completeGroups finalizedSeals
                forM_ admissions $ \admission ->
                  let census = admittedCandidateNativeCensus admission in
                  Native.nativeCensusSourceRequirements census (Native.nativeCensusGroupObservations census)
                    >>= validateSourceBacking context
                forM_ exact $ \scope -> scopeHistoricalSourceRequirements scope >>= validateSourceBacking context
                let retainedNames = Set.fromList (map packageTargetName validationTargets)
                    requiredNames = Set.unions
                      [Map.keysSet (packageLinkIndexTargetRoots packageLinks)
                      ,Map.keysSet (packageLinkIndexTargetOwners packageLinks)
                      ,Set.fromList [name | (name,_) <- Map.keys (packageLinkIndexHomeRoots packageLinks)]
                      ,Map.keysSet (packageLinkIndexPriorHomeGroups packageLinks)
                      ,Set.fromList [name | (name,_,_) <- Map.keys (packageLinkIndexOriginalRoots packageLinks)]]
                unless (length validationTargets == Set.size retainedNames && retainedNames == requiredNames)
                  (Left "final validation target census differs from issued package targets")
                case kind of
                  SegmentOriginalFacts -> Right ()
                  OrdinaryProductFacts -> do
                    let actualPrograms = Map.fromList [(T.pack name,program) | (name,program) <- targets]
                        retainedPrograms = Map.fromList [(packageTargetName target,packageTargetProgram target)
                          | target <- validationTargets]
                    unless (length targets == Map.size actualPrograms && actualPrograms == retainedPrograms)
                      (Left "serialized ordinary targets differ from retained final targets")
                forM_ validationRows $ \(target,result) -> do
                  witnesses <- result
                  validatePriorHomeGroups context (historicalHomeGroups target)
                  validateTargetOriginalUses (packageTargetName target) context (packageTargetLocalHomeBindings target)
                    witnesses (Map.keysSet (packageTargetOriginalImports target))
                  let name = packageTargetName target
                      declared = Map.fromList
                        [((reference,binder),map fst roots)
                        | ((targetName,reference,binder),roots) <- Map.toAscList (packageLinkIndexOriginalRoots packageLinks)
                        , targetName == name]
                  unless (declared == packageTargetOriginalImports target)
                    (Left "Original use package roots differ from final target")
                  roots <- forM [identity | NativeInputRow identity _ _ _ (PackageOwner _ _ _) <- witnesses] $ \identity ->
                    maybe (Left "validation target package import lacks its occurrence") Right
                      (Map.lookup identity (Map.findWithDefault Map.empty name (packageLinkIndexTargetOwners packageLinks)))
                  validatePackageTargetRoots
                    (Map.singleton name (Map.findWithDefault [] name (packageLinkIndexTargetRoots packageLinks)))
                    (Map.singleton name roots)
                Right context) :: Either String result
            forM_ (Map.elems (packageLinkIndexPriorHomeGroups packageLinks)) $ \groups ->
              if Map.null groups then Right () else case prior of
                Nothing -> Left "prior HOME package root lacks its immediate predecessor"
                Just previous -> validatePriorHomeGroups previous groups
            let priorHomeKeys = Set.fromList
                  [coordinate | groups <- Map.elems (packageLinkIndexPriorHomeGroups packageLinks)
                  , coordinate <- Map.keys groups]
                historicalHomeKeys = Set.unions (map (Map.keysSet . historicalHomeGroups) validationTargets)
            if or (Map.elems packageConflicts)
              then Left "prior native package owner changed its captured interface"
              else Right ()
            if not (expectedProductCoordinates `Set.isSubsetOf` Set.unions [homeProductKeys, priorHomeKeys, historicalHomeKeys])
              then Left ("HOME package root has no issued native product: products="
                  ++ show homeProductKeys
                  ++ " expected=" ++ show expectedHomeRoots)
              else Right ()
            if Map.keysSet homeRoots /= expectedHomeRoots
              then Left "fresh HOME package roots were not consumed exactly"
              else Right ()
            Right (certificateBytes,versions,context,writes ++ packageInterfaceWrites)

-- Selection consumes the same witnesses that issue the item certificate.
-- Compiler-only names outside this executable closure create no value demand.
encodeCertifiedItemProductsWithInputs :: HscEnv -> TargetCertificationContext -> ItemPackageSelection
  -> IO (Either String (BS.ByteString,Set.Set (SymbolIdentity,Word64)))
encodeCertifiedItemProductsWithInputs env context selection = do
  certified <- certifyItemProducts env context selection
  pure $ do
    (bytes,witnesses) <- certified
    inputs <- retainedInputClosure context witnesses
    pure (bytes,inputs)

retainedInputClosure :: TargetCertificationContext -> [GlobalWitness]
  -> Either String (Set.Set (SymbolIdentity,Word64))
retainedInputClosure context = retainedInputClosureUsing (lookupTargetGroup context)

retainedInputClosureFromWitnesses :: Map.Map BinderOwner (CertifiedGroupFor reference) -> [GlobalWitnessFor reference]
  -> Either String (Set.Set (SymbolIdentity,Word64))
retainedInputClosureFromWitnesses groups = retainedInputClosureUsing (`Map.lookup` groups)

retainedInputClosureUsing :: (BinderOwner -> Maybe (CertifiedGroupFor reference)) -> [GlobalWitnessFor reference]
  -> Either String (Set.Set (SymbolIdentity,Word64))
retainedInputClosureUsing lookupGroup = visit Set.empty Set.empty
  where
    visit _ inputs [] = Right inputs
    visit seen inputs (NativeInputRow identity _ _ _ owner:pending) = case owner of
      RetainedOwner generation -> visit seen (Set.insert (identity,generation) inputs) pending
      PackageOwner _ _ _ -> visit seen inputs pending
      -- Hidden retained capture requirements remain with Rust's exact selected
      -- native closure; Haskell does not infer an empty executable closure.
      OriginalBindingOwner _ -> visit seen inputs pending
      SourceOwner unit name version ordinal -> do
        let coordinate = (unit,name,version,ordinal)
        group <- maybe (Left ("executable input demand lacks its certified native group: " ++ show coordinate))
          Right (lookupGroup coordinate)
        unless (identity `elem` certifiedGroupBinders group)
          (Left ("source dependency is absent from its exact certified group: " ++ show (identity,coordinate)))
        if coordinate `Set.member` seen then visit seen inputs pending
        else visit (Set.insert coordinate seen) inputs (certifiedGroupGlobals group ++ pending)

certifyItemProducts :: HscEnv -> TargetCertificationContext -> ItemPackageSelection
  -> IO (Either String (BS.ByteString,[GlobalWitness]))
certifyItemProducts env context selection = do
  let program = itemSelectionProgram selection
  packageRef <- newIORef []
  timing <- readTimingEnabled
  (resolveWitness,_) <- newPackageWitnessResolver timing env
  let resolvePackage identity = case Map.lookup (symbolUnit identity,symbolModule identity) (targetModulePackages context) of
        Just (path,seal) -> pure (Right (PackageImportRoot
          (T.unpack (symbolUnit identity)) (T.unpack (symbolModule identity)) path (T.unpack seal)))
        Nothing -> resolveWitness identity
  globals <- forM (programGlobals program) $ \global ->
    encodeGlobalWitness env resolvePackage packageRef (targetOriginalReferences context) (targetBinderOwners context)
      (targetHomeModules context) (globalIdentity global) (globalRep global)
      (globalEntrySignature global >>= \(SignatureId index) ->
        at (programSignatures program) (fromIntegral index))
      (globalRequiredEvaluated global) (globalRequiredGeneration global)
  certifyLocalPackageExports env resolvePackage packageRef [program]
  packages <- Map.fromListWith Set.union . map
    (\(unit,name,path,seal) -> ((unit,name),Set.singleton (path,seal))) <$> readIORef packageRef
  validated <- forM (Map.toAscList packages) $ \(owner,choices) ->
    case Set.toAscList choices of
      [(path,seal)]
        | Set.member path (targetHeldPackagePaths context)
        , Map.lookup owner (targetModulePackages context) == Just (path,seal) -> pure (Right Nothing)
      [(path,seal)] -> do
        captured <- try (BS.readFile path) :: IO (Either IOException BS.ByteString)
        pure $ do
          bytes <- either (const (Left "item package interface unavailable")) Right captured
          if digest bytes /= seal then Left "item package interface changed" else pure ()
          case Map.lookup owner (targetModulePackages context) of
            Just previous | previous /= (path,seal) -> Left "item replaces an original package selection"
            Just _ -> Right Nothing
            Nothing -> Right (Just (owner,path,seal))
      _ -> pure (Left "item package owner selected more than one interface")
  pure $ do
    witnesses <- sequence globals
    additions <- catMaybes <$> sequence validated
    validateTargetOriginalUses (itemSelectionTarget selection) context (itemSelectionLocalHomeBindings selection) witnesses
      (Set.fromList [(reference,binder) | (_,reference,binder) <- Map.keys (itemSelectionOriginalRoots selection)])
    let bytes = toStrictByteString $ array [encodeString "TPCERT",encodeWord 14,
          array [encodeString "segment-item",list encodeFullWitness witnesses,
            list (\((unit,name),path,seal) -> array [encodeString unit,encodeString name,
              encodeString (T.pack path),encodeString seal]) additions,
            encodeItemPackageSelection selection]]
    Right (bytes,witnesses)

encodeItemPackageSelection :: ItemPackageSelection -> Encoding
encodeItemPackageSelection selection = array
  [ encodeWord 3
  , encodeBytes (itemSelectionStageSha256 selection)
  , encodeBytes (SHA256.hash (encodeWireProgram (itemSelectionProgram selection)))
  , encodeString (itemSelectionTarget selection)
  , list encodeLink (itemSelectionTargetRoots selection)
  , list encodeHomePackageRoot (Map.toAscList (itemSelectionHomeRoots selection))
  , list encodeOriginalUseRoot (Map.toAscList (itemSelectionOriginalRoots selection))
  ]

encodeFullWitness :: GlobalWitness -> Encoding
encodeFullWitness (NativeInputRow identity rep signature evaluated owner) = array
  [encodeReceiptIdentity identity,encodeRep rep,maybe encodeNull encodeSignature signature,
   encodeBool (isGuaranteedEvaluated evaluated),case owner of
    SourceOwner unit name version ordinal -> array [encodeString "source",encodeString unit,
      encodeString name,maybe encodeNull encodeString version,encodeWord ordinal,encodeReceiptIdentity identity]
    RetainedOwner generation -> array [encodeString "retained",encodeReceiptIdentity identity,encodeWord64 generation]
    OriginalBindingOwner reference -> encodeOriginalBinding reference
    PackageOwner unit name seal -> array [encodeString "package",encodeString unit,
      encodeString name,encodeString seal,encodeReceiptIdentity identity]]

-- Raw staged coordinates remain Nothing in the receipt. Their issuing context
-- associates that coordinate with the finalized native identity; historical
-- Just coordinates always select their own exact version.
type NativeSourceSeals = Map.Map (T.Text,T.Text,Maybe T.Text) (T.Text,T.Text,T.Text)

-- These pure comparisons validate observations; only certification constructs
-- the opaque context that carries them between stages.
data NativeSourceSealFailure
  = NativeSourceSealMissing (T.Text,T.Text,Maybe T.Text)
  | NativeSourceSealConflict (T.Text,T.Text,Maybe T.Text)
  | NativeSourceSealVersionMismatch (T.Text,T.Text,Maybe T.Text) T.Text
  deriving (Eq,Show)

renderNativeSourceSealResult :: Either NativeSourceSealFailure a -> Either String a
renderNativeSourceSealResult = either (Left . show) Right

lookupNativeSourceSeal :: NativeSourceSeals -> (T.Text,T.Text,Maybe T.Text)
  -> Either NativeSourceSealFailure (T.Text,T.Text,T.Text)
lookupNativeSourceSeal seals coordinate@(_,_,requested) = case Map.lookup coordinate seals of
  Nothing -> Left (NativeSourceSealMissing coordinate)
  Just seal@(version,_,_) -> case requested of
    Just expected | expected /= version -> Left (NativeSourceSealVersionMismatch coordinate version)
    _ -> Right seal

mergeNativeSourceSeals :: NativeSourceSeals -> NativeSourceSeals -> Either NativeSourceSealFailure NativeSourceSeals
mergeNativeSourceSeals left right = foldM insert left (Map.toAscList right)
  where
    insert known (coordinate,seal@(version,iface,native)) = version `seq` iface `seq` native `seq` case Map.lookup coordinate known of
      Just previous | previous /= seal -> Left (NativeSourceSealConflict coordinate)
      _ -> Right (Map.insert coordinate seal known)

admittedNativeSourceSeals :: Maybe ExactScope -> [ModuleCandidate] -> Either NativeSourceSealFailure NativeSourceSeals
admittedNativeSourceSeals exact cached = foldM add Map.empty
  ([((T.pack (candidateUnit candidate),T.pack (candidateModule candidate)),
      (T.pack (candidateModuleVersion candidate),T.pack (candidateInterfaceSha256 candidate),
       T.pack (candidateProductSha256 candidate))) | candidate <- cached]
   ++ [((T.pack (originalUnit product),T.pack (originalModule product)),
      (T.pack (originalVersion product),T.pack (originalIfaceSha256 product),
       T.pack (originalProductSha256 product)))
      | scope <- maybe [] pure exact, product <- scopeProducts scope]
   ++ [((T.pack unit,T.pack name),(T.pack version,T.pack iface,T.pack native))
      | scope <- maybe [] pure exact, ((unit,name,version,iface,native),_) <- scopeHistoricalNativeGroups scope])
  where
    add known ((unit,name),seal@(version,_,_)) =
      mergeNativeSourceSeals known (Map.singleton (unit,name,Just version) seal)

finalizeNativeSourceSeals :: NativeSourceSeals
  -> Map.Map (T.Text,T.Text) (T.Text,T.Text,T.Text,T.Text)
  -> Map.Map (String,String) String -> Either NativeSourceSealFailure NativeSourceSeals
finalizeNativeSourceSeals inherited emitted versions = foldM step inherited (Map.toAscList emitted)
  where
    step known ((unit,name),(provisional,iface,native,_)) = do
      let version = maybe provisional T.pack (Map.lookup (T.unpack unit,T.unpack name) versions)
      -- Only products with an issued identity context supply a fresh version.
      -- Missing derivation facts cannot become external native graph evidence.
      if T.null version then Right known else
        mergeNativeSourceSeals known (Map.fromList
          [((unit,name,Nothing),(version,iface,native)),((unit,name,Just version),(version,iface,native))])

-- Native identity binds the finite retained graph. Local promoted edges name
-- nodes rather than recursively derived versions, so cycles remain finite.
retainedNativeVersions
  :: Maybe FilePath -> NativeSourceSeals
  -> Map.Map (T.Text,T.Text) (T.Text,T.Text,T.Text,T.Text)
  -> Map.Map (T.Text,T.Text) (Set.Set (FilePath,T.Text))
  -> [Product] -> [(Product,ProductGroup,[GlobalWitness])]
  -> Either String (Map.Map (String,String) String)
retainedNativeVersions outputRoot inherited emitted packages products rows = do
  -- Local edges carry coordinates, so even recursive components can reuse
  -- their exact encoded nodes across all roots in this settlement.
  encoded <- Map.traverseWithKey encodeNode promoted
  versions <- forM (Map.keys promoted) $ \root -> do
    reachable <- closure Set.empty [root]
    let nodes = map (encoded Map.!) (Set.toAscList reachable)
        header = toStrictByteString (encodeListLen (fromIntegral (Set.size reachable)))
        (unit,name) = root
        prefix len = BS.pack [fromIntegral ((fromIntegral len :: Word64) `shiftR` shift)
          | shift <- [56,48..0]]
        frame ctx bytes = SHA256.update (SHA256.update ctx (prefix (BS.length bytes))) bytes
        base = foldl' frame SHA256.init ["retained-core-home-v1",TE.encodeUtf8 unit,TE.encodeUtf8 name]
        size = foldl' (\total bytes -> total + BS.length bytes) (BS.length header) nodes
        graph = SHA256.update (SHA256.update base (prefix size)) header
        version = renderDigest (SHA256.finalize (foldl' SHA256.update graph nodes))
    pure ((T.unpack unit,T.unpack name),T.unpack version)
  pure (Map.fromList versions)
  where
    key product = (productUnit product,productModule product)
    promoted = Map.fromList [(key product,product) | product <- products
      , RetainedCoreProduct <- [productOrigin product]]
    groups = Map.union (Map.fromListWith Map.union
      [(key product,Map.singleton (productGroupOrdinal group) witnesses)
      | (product,group,witnesses) <- rows]) (Map.map (const Map.empty) promoted)
    lookupSeal coordinate@(unit,name,version) = renderNativeSourceSealResult $ do
      let current = case (version,Map.lookup (unit,name) emitted) of
            (Nothing,Just (final,iface,native,_)) | not (T.null final) ->
              Map.singleton coordinate (final,iface,native)
            _ -> Map.empty
      seals <- mergeNativeSourceSeals inherited current
      lookupNativeSourceSeal seals coordinate
    children = Map.map (Set.fromList . dependencies) groups
    dependencies owned =
      [dependency | witnesses <- Map.elems owned,NativeInputRow _ _ _ _ (SourceOwner unit name Nothing _) <- witnesses
      , let dependency = (unit,name),Map.member dependency promoted]
    closure visited [] = Right visited
    closure visited (owner:pending)
      | owner `Set.member` visited = closure visited pending
      | otherwise = case Map.lookup owner children of
          Nothing -> Left "native demand graph lacks a promoted group inventory"
          Just deps -> closure (Set.insert owner visited) (Set.toList deps ++ pending)
    encodeNode owner@(unit,name) product = do
      (_,_,nativeSha,packageSha) <- maybe
        (Left ("native demand graph lacks emitted promoted seals at " ++ show owner)) Right (Map.lookup owner emitted)
      owned <- maybe (Left "native demand graph lacks retained groups") Right (Map.lookup owner groups)
      encodedGroups <- forM (Map.toAscList owned) $ \(ordinal,witnesses) -> do
        edges <- traverse encodeEdge witnesses
        pure (array [encodeWord ordinal,list id edges])
      pure (toStrictByteString (array [encodeString unit,encodeString name,encodeString (productEvidenceSha product),
        encodeString nativeSha,encodeString packageSha,list id encodedGroups]))
    encodeEdge (NativeInputRow identity _ _ _ owner) = case owner of
      SourceOwner unit name version ordinal
        | version == Nothing && Map.member (unit,name) promoted -> Right (array
            [encodeString "local-source",encodeString unit,encodeString name,encodeWord ordinal,encodeReceiptIdentity identity])
        | otherwise -> do
            (finalVersion,ifaceSha,nativeSha) <- lookupSeal (unit,name,version)
            pure (array [encodeString "source",array (map encodeString [unit,name,finalVersion,ifaceSha,nativeSha]),
              encodeWord ordinal,encodeReceiptIdentity identity])
      RetainedOwner generation -> Right (array
        [encodeString "retained",encodeReceiptIdentity identity,encodeWord64 generation])
      OriginalBindingOwner reference -> Right (array
        [encodeString "original-binding",encodeOriginalBinding reference,encodeReceiptIdentity identity])
      PackageOwner unit name sha -> do
        path <- case Map.lookup (unit,name) packages of
          Just options | [(selected,selectedSha)] <- Set.toAscList options,selectedSha == sha -> Right selected
          _ -> Left "native demand graph lacks an exact package path seal"
        let relative = capturedPackagePath sha
            sealedPath = case outputRoot of
              Just root | path == root </> relative -> relative
              _ -> path
        pure (array [encodeString "package",encodeString unit,encodeString name,
          encodeString sha,encodeReceiptIdentity identity,encodeString (T.pack sealedPath)])

-- A locally emitted package value may have no incoming global edge. Its exact
-- defining interface must still be retained before it is offered to later
-- turns. One canonical binder proves each module's selected interface;
-- ordinary package demands independently prove their own canonical binder.
-- Noncanonical compiler helpers remain internal and do not supply evidence.
certifyLocalPackageExports :: HscEnv -> PackageWitnessResolver
  -> IORef [PackageWitness] -> [WireProgram] -> IO ()
certifyLocalPackageExports env resolvePackage packageRef programs = do
  observed <- readIORef packageRef
  let witnessed = Set.fromList [(unit, name) | (unit, name, _, _) <- observed]
      candidates = Map.fromListWith (++)
        [ ((symbolUnit identity, symbolModule identity), [identity])
        | program <- programs, group <- programBindings program
        , TopBinding identity binding <- case group of
            NonRecursive top -> [top]
            Recursive tops -> tops
        , not (toUnitId (moduleUnit (symbolOwner identity)) `Set.member` hsc_all_home_unit_ids env)
        , symbolNamespace identity == "value"
        , eligible program (heapBindingRhs binding) ]
  mapM_ (select . Set.toAscList . Set.fromList . snd)
    (Map.toAscList (Map.withoutKeys candidates witnessed))
  where
    eligible _ (Bytes _) = False
    eligible program (Constructor (ConstructorId index) _) =
      maybe False ((== LiftedRefRep) . constructorResultRep)
        (at (programConstructors program) (fromIntegral index))
    eligible _ _ = True
    select [] = pure ()
    select (identity : rest) = resolvePackage identity >>= \case
      Left _ -> select rest
      Right witness -> modifyIORef' packageRef
        ((symbolUnit identity, symbolModule identity, packagePath witness,
          T.pack (packageSha256 witness)) :)

freshGroup :: Maybe Inventory.StageNativeInventory
  -> Map.Map (T.Text,T.Text,Word) [Effect.YieldSite]
  -> (T.Text,T.Text) -> ProjectedGroup -> Either OriginalInventoryRefusal ProductGroup
freshGroup inventory metadata owner@(unit,name) group = case inventory of
  Just stage -> case Map.lookup key (Inventory.inventoryGroups stage) of
    Just admitted | Inventory.EmittedHomeGroupBacking{} <- Inventory.admittedGroupBacking admitted ->
      Right (ProductGroup ordinal (Inventory.admittedGroupBinders admitted)
        (EmittedInputs (Inventory.admittedGroupInputs admitted)) sites)
    _ -> Left (MissingEmittedGroup key)
  Nothing -> do
    rows <- case projectedNativeInputRows group of
      Left (MissingNativeInputSignature identity (SignatureId index) count) ->
        Left (MissingFreshSignature owner ordinal identity index count)
      Right values -> Right values
    let globals = [CandidateGlobal
          { candidateGlobalIdentity = recordedInputIdentity row
          , candidateGlobalRep = recordedInputRep row
          , candidateGlobalSignature = recordedInputSignature row
          , candidateGlobalEvaluated = isGuaranteedEvaluated (recordedInputEvaluation row)
          , candidateGlobalGeneration = (\(Generation generation) -> fromIntegral generation) <$> recordedInputOwner row
          } | row <- rows]
    pure (ProductGroup ordinal (projectedBinders group) (DataInputs globals) (Right Nothing))
  where
    ordinal = fromIntegral (projectedOriginalOrdinal group)
    key = NativeKey.NativeGroupKey (NativeKey.ModuleOwnerKey unit name) Nothing
      (NativeKey.groupOrdinal (projectedOriginalOrdinal group))
    sites = case Map.lookup (unit,name,ordinal) metadata of
      Just [] -> Right (Just emptySiteBytes)
      Just selected -> Right (Just (toStrictByteString (encodeAsks selected)))
      Nothing | null (projectedSites (projectedBody group)) -> Right (Just emptySiteBytes)
      _ -> Left "fresh original group lacks producer-sealed typed-site metadata"

emptySiteBytes :: BS.ByteString
emptySiteBytes = toStrictByteString (encodeAsks [])

-- The same inventory supplied the emitted modules and checked each local
-- destination against its binders. Imported edges still require the current
-- certification context, and package evidence is selected at publication.
certifyEmittedInput :: HscEnv -> PackageWitnessResolver -> IORef [PackageWitness]
  -> Map.Map SymbolIdentity WorldOriginalReference -> Map.Map SymbolIdentity BinderOwner
  -> Set.Set (T.Text,T.Text) -> Set.Set (T.Text,T.Text)
  -> Inventory.RecordedNativeInput -> IO (Either String GlobalWitness)
certifyEmittedInput env resolvePackage packageRef references binders homeModules emittedOwners row =
  case recordedInputOwner row of
    Inventory.RetainedGenerationInput (Generation generation) -> issued (RetainedOwner generation)
    Inventory.WorldOriginalInput reference
      | Map.lookup identity references == Just reference -> issued (OriginalBindingOwner reference)
      | otherwise -> pure (Left "emitted Original input differs from the selected reference")
    Inventory.HomeGroupInput (NativeKey.NativeGroupKey (NativeKey.ModuleOwnerKey unit name) version ordinal) ->
      let selected = NativeKey.sha256HexText <$> version
          index = NativeKey.groupOrdinalWord ordinal
          local = version == Nothing && Set.member (unit,name) emittedOwners
      in if local || Map.lookup identity binders == Just (unit,name,selected,index)
        then issued (SourceOwner unit name selected index)
        else pure (Left "emitted HOME input differs from the selected source group")
    -- Admission already fixed the edge kind. Certification can supply a
    -- package witness or refuse the row, never redirect it to a HOME binder.
    Inventory.ExternalPackageInput Inventory.UnresolvedPackageDemand
      | Map.member identity references || Map.member identity binders ->
          pure (Left "emitted package input conflicts with an admitted HOME binding")
      | otherwise -> do
          package <- externalPackageOwner env resolvePackage packageRef homeModules identity
          pure ((<$ row) <$> package)
    Inventory.ExternalPackageInput Inventory.CertifiedPackageEvidence{} ->
      pure (Left "emitted input unexpectedly carries borrowed package evidence")
  where
    identity = recordedInputIdentity row
    issued owner = pure (Right (owner <$ row))

at :: [a] -> Int -> Maybe a
at _ index | index < 0 = Nothing
at values index = case drop index values of
  value : _ -> Just value
  [] -> Nothing

-- Native publication additionally requires ProductReady. This is not a
-- predicate for fresh SOURCE selection, which precedes product admission.
readyNativeProductSourceSha256 :: DependencyEvidence -> String -> String -> Maybe T.Text
readyNativeProductSourceSha256 evidence unit name = do
  node <- find (\item -> dependencyModuleUnit item == unit
    && dependencyModuleName item == name
    && not (dependencyModuleBoot item)
    && dependencyModuleProduct item == ProductReady)
    (dependencyModules evidence)
  source <- find ((== dependencyModuleSource node) . dependencySourcePath)
    (dependencySources evidence)
  pure (T.pack (dependencySourceSha256 source))

encodeGlobalWitness
  :: HscEnv -> PackageWitnessResolver -> IORef [PackageWitness]
  -> Map.Map SymbolIdentity WorldOriginalReference -> Map.Map SymbolIdentity BinderOwner
  -> Set.Set (T.Text, T.Text)
  -> SymbolIdentity -> RuntimeRep -> Maybe Signature -> Bool -> Maybe Word64
  -> IO (Either String GlobalWitness)
encodeGlobalWitness env resolvePackage packageRef references binders homeModules identity rep signature evaluated generation = do
  selected <- case generation of
    Just wanted -> pure (Right (RetainedOwner wanted))
    Nothing | Just reference <- Map.lookup identity references -> pure (Right (OriginalBindingOwner reference))
    Nothing -> case Map.lookup identity binders of
      Just (unit, name, version, ordinal) -> pure (Right (SourceOwner unit name version ordinal))
      Nothing -> externalPackageOwner env resolvePackage packageRef homeModules identity
  pure $ do
    owner <- selected
    Right (NativeInputRow identity rep signature (evaluationGuarantee evaluated) owner)

externalPackageOwner :: HscEnv -> PackageWitnessResolver -> IORef [PackageWitness]
  -> Set.Set (T.Text,T.Text) -> SymbolIdentity -> IO (Either String WitnessOwner)
externalPackageOwner env resolvePackage packageRef homeModules identity
  | (symbolUnit identity, symbolModule identity) `Set.member` homeModules
      || toUnitId (moduleUnit (symbolOwner identity)) `Set.member` hsc_all_home_unit_ids env =
      pure (Left ("external home global has no certified source group: " ++ show identity))
  | otherwise = packageOwner resolvePackage packageRef identity

symbolOwner :: SymbolIdentity -> Module
symbolOwner identity = mkModule (stringToUnit (T.unpack (symbolUnit identity)))
  (mkModuleName (T.unpack (symbolModule identity)))

packageOwner :: PackageWitnessResolver -> IORef [PackageWitness] -> SymbolIdentity
  -> IO (Either String WitnessOwner)
packageOwner resolvePackage packageRef identity = do
  selected <- resolvePackage identity
  case selected of
    Left reason -> pure (Left reason)
    Right witness -> do
      let sha = T.pack (packageSha256 witness)
      modifyIORef' packageRef ((symbolUnit identity,
        symbolModule identity, packagePath witness, sha) :)
      pure (Right (PackageOwner
        (symbolUnit identity) (symbolModule identity) sha))

-- Receipt paths stay absolute. The native graph binds this exact output member
-- independently of the temporary directory used for the current transaction.
capturedPackagePath :: T.Text -> FilePath
capturedPackagePath seal = "package-interfaces" </> T.unpack seal ++ ".hi"

-- Capture only witnesses actually selected by this certification. Existing
-- tokens already own their bytes; digest-keyed sharing avoids rereading or
-- copying the same interface for multiple module references.
captureSelectedPackageWitnesses
  :: FileOffer -> FilePath -> Map.Map (T.Text,T.Text) (FilePath,ArtifactBytes)
  -> [PackageWitness]
  -> IO (Either String (Map.Map (T.Text,T.Text) (FilePath,ArtifactBytes),[(FilePath,DeliveredArtifact)]))
captureSelectedPackageWitnesses offered outDir captured witnesses = do
  let selected = Map.fromListWith Set.union
        [((unit,name),Set.singleton (path,seal)) | (unit,name,path,seal) <- witnesses]
      initial = Map.fromList [(T.pack (artifactSha256 body),body) | (_,body) <- Map.elems captured]
      conflicts = Map.intersectionWith (\options (_,body) ->
        any ((/= T.pack (artifactSha256 body)) . snd) (Set.toList options)) selected captured
  if or (Map.elems conflicts) || any ((/= 1) . Set.size . Set.map snd) (Map.elems selected)
    then pure (Left "package owner selected more than one interface")
    else do
      result <- foldM capture (Right (Map.empty,initial)) (Map.toAscList selected)
      case result of
        Left reason -> pure (Left reason)
        Right (rows,bodies) -> do
          let path seal = outDir </> capturedPackagePath seal
              used = Map.restrictKeys bodies (Set.fromList (Map.elems rows))
              writes = [(path seal,body) | (seal,body) <- Map.toAscList used]
          when (not (null writes)) $ createDirectoryIfMissing True (outDir </> "package-interfaces")
          delivered <- forM writes $ \(destination,body) -> do
            output <- deliverArtifact offered body (BS.writeFile destination (artifactBytes body))
            pure (destination,output)
          pure (Right (Map.map (\seal -> (path seal,bodies Map.! seal)) rows,delivered))
  where
    capture failure@(Left _) _ = pure failure
    capture (Right (rows,bodies)) (owner,options) = do
      let (source,seal) = Set.findMin options
      found <- case Map.lookup seal bodies of
        Just body -> pure (Right body)
        Nothing -> do
          bytes <- try (BS.readFile source) :: IO (Either IOException BS.ByteString)
          pure $ case bytes of
            Left _ -> Left "selected package interface is unavailable during capture"
            Right value -> let body = captureArtifactBytes value in
              if T.pack (artifactSha256 body) == seal then Right body
              else Left "selected package interface changed during capture"
      pure $ do
        body <- found
        Right (Map.insert owner seal rows,Map.insert seal body bodies)

type PackageGlobalResolver = SymbolIdentity -> IO (Either String (Id, PackageImportRoot))
type PackageWitnessResolver = SymbolIdentity -> IO (Either String PackageImportRoot)

captureCandidatePackageEvidence :: ModuleCandidate
  -> IO (Either String PackageImportEvidence)
captureCandidatePackageEvidence candidate = do
  let readPart path sha bound = do
        body <- case candidateInputCustody candidate of
          Just custody -> capturedRequestInputToken custody path sha
          Nothing -> captureArtifactBytes <$> readFileAtMost path (bound + 1)
        when (artifactLength body > bound)
          (fail "candidate package capture exceeds its consumer byte bound")
        pure body
  interfaceRead <- try (readPart (candidateInterface candidate)
    (candidateInterfaceSha256 candidate) (32 * 1024 * 1024))
    :: IO (Either IOException ArtifactBytes)
  packageRead <- try (readPart (candidatePackageImports candidate)
    (candidatePackageImportsSha256 candidate) (4 * 1024 * 1024))
    :: IO (Either IOException ArtifactBytes)
  pure $ do
    interfaceBody <- either
      (const (Left "candidate interface is unavailable during package capture"))
      Right interfaceRead
    packageBody <- either
      (const (Left "candidate package evidence is unavailable during package capture"))
      Right packageRead
    if artifactSha256 interfaceBody /= candidateInterfaceSha256 candidate
        || artifactSha256 packageBody /= candidatePackageImportsSha256 candidate
      then Left "candidate package evidence changed during package capture"
      else decodeCapturedPackageImports
        (ExactIfaceArtifact
          (candidateUnit candidate)
          (candidateModule candidate)
          (candidateInterface candidate)
          (candidateInterfaceSha256 candidate)
          [])
        (artifactBytes packageBody)

data PackageDeclarationCatalog = PackageDeclarationCatalog
  { catalogOwner :: Module
  , catalogParents :: Map.Map OccName [Name]
  , catalogWiredGlobals :: Map.Map OccName (Map.Map Name TyThing)
  }

-- The captured interface owns canonical parent Names and wired exports. Index
-- their occurrences once; loading a demanded parent still uses GHC's interface
-- loader and never reconstructs a Name from its spelling.
packageDeclarationCatalog :: Module -> ModIface -> PackageDeclarationCatalog
packageDeclarationCatalog owner iface = PackageDeclarationCatalog owner parents wired
  where
    owned name = nameModule_maybe name == Just owner
    parents = Map.fromListWith (flip (++))
      [ (occurrence, [ifName declaration])
      | (_, declaration) <- mi_decls iface
      , owned (ifName declaration)
      , occurrence <- Set.toAscList (Set.fromList
          (nameOccName (ifName declaration) : ifaceDeclImplicitBndrs declaration))
      , isVarOcc occurrence ]
    wired = Map.fromListWith Map.union
      [ (nameOccName name, Map.singleton name thing)
      | (name, thing) <- packageWiredGlobals owner iface ]

packageWiredGlobals :: Module -> ModIface -> [(Name, TyThing)]
packageWiredGlobals owner iface =
  [ (name, thing)
  | available <- mi_exports iface, exported <- availNames available
  , owned exported
  , parent <- maybe [] pure (wiredInNameTyThing_maybe exported)
  , thing@(AnId _) <- parent : implicitTyThings parent
  , let name = getName thing
  , owned name, isVarOcc (nameOccName name) ]
  where
    owned name = nameModule_maybe name == Just owner

type PackageGlobalLookup = OccName -> IO (MaybeErr () TyThing)

-- Catalogs belong to one environment and one operation. Never carry a
-- declaration lookup across a recovery frontier or into publication.
type PackageCatalogLoader = Module -> IO (Either String (PackageGlobalLookup, PackageImportRoot))

newPackageCatalogLoader :: HscEnv -> IO (PackageCatalogLoader, IO (Integer,Integer))
newPackageCatalogLoader env = do
  catalogs <- newIORef Map.empty
  let load owner = do
        interfaces <- readIORef catalogs
        case Map.lookup owner interfaces of
          Just value -> pure value
          Nothing -> do
            loaded <- loadPackageInterface env owner
            value <- case loaded of
              Left reason -> pure (Left reason)
              Right (iface, witness) -> do
                unchanged <- validatePackageImportRoot env witness
                let catalog = packageDeclarationCatalog owner iface
                pure ((canonicalPackageGlobal env catalog, witness) <$ unchanged)
            modifyIORef' catalogs (Map.insert owner value)
            pure value
      counts = do
        interfaces <- readIORef catalogs
        pure (fromIntegral (Map.size interfaces),
          fromIntegral (length [() | Right _ <- Map.elems interfaces]))
  pure (load,counts)

-- One certification uses one environment and checks each defining interface
-- around its read. Only a successful lookup of the full symbol can witness
-- another use. Each use still contributes its own row and publication check.
newPackageWitnessResolver :: Bool -> HscEnv
  -> IO (PackageWitnessResolver, IO (Integer, Integer, Integer, Integer))
newPackageWitnessResolver timing env = do
  (load,catalogCounts) <- newPackageCatalogLoader env
  witnesses <- newIORef Map.empty
  requests <- newIORef 0
  resolutions <- newIORef 0
  let resolve identity = do
        when timing $ modifyIORef' requests (+ 1)
        known <- readIORef witnesses
        case Map.lookup identity known of
          Just witness -> pure (Right witness)
          Nothing -> do
            when timing $ modifyIORef' resolutions (+ 1)
            resolvePackageGlobalUsing load identity >>= \case
              Left reason -> pure (Left reason)
              Right (_, witness) -> do
                modifyIORef' witnesses (Map.insert identity witness)
                pure (Right witness)
      counts = do
        (owners,built) <- catalogCounts
        requested <- readIORef requests
        resolved <- readIORef resolutions
        pure (requested, resolved, owners,built)
  pure (resolve, counts)

-- Recovery consumes the actual canonical Id for each root in request order.
-- Recheck each selected owner once after all lookup-induced interface loads.
resolvePackageGlobals :: HscEnv -> [SymbolIdentity] -> IO (Either String [Id])
resolvePackageGlobals env identities = do
  (load,counts) <- newPackageCatalogLoader env
  let go selected acc [] = do
        checked <- foldM validate (Right ()) (Map.elems selected)
        pure (reverse acc <$ checked)
      go selected acc (identity:rest) =
        resolvePackageGlobalUsing load identity >>= \case
          Left reason -> pure (Left reason)
          Right (identifier,witness) -> go
            (Map.insert (symbolOwner identity) (identity,witness) selected) (identifier:acc) rest
      validate failure@(Left _) _ = pure failure
      validate (Right ()) (identity,witness) =
        validatePackageImportRoot env witness >>= \case
          Left reason -> pure (Left (packageRefusal identity reason))
          Right () -> pure (Right ())
  result <- go Map.empty [] identities
  timing <- readTimingEnabled
  when timing $ do
    (owners,_) <- counts
    emitCount timing "prepared_recover_package_owner_loads" owners
  pure result

-- Recovery and certification share one canonical package owner. The Id comes
-- from the exact interface's structural declaration, including implicit tops.
resolvePackageGlobal :: HscEnv -> PackageGlobalResolver
resolvePackageGlobal env identity = do
  let load owner = do
        found <- loadPackageInterface env owner
        pure $ fmap (\(iface, witness) ->
          (canonicalPackageGlobalOnce env owner iface, witness)) found
  selected <- resolvePackageGlobalUsing load identity
  case selected of
    Left reason -> pure (Left reason)
    Right (identifier, witness) -> do
      unchanged <- validatePackageImportRoot env witness
      pure $ case unchanged of
        Left reason -> Left (packageRefusal identity reason)
        Right () -> Right (identifier, witness)

loadPackageInterface :: HscEnv -> Module
  -> IO (Either String (ModIface, PackageImportRoot))
loadPackageInterface env owner = do
  found <- packageImportRoot env owner
  case found of
    Left reason -> pure (Left reason)
    Right witness -> do
      exact <- readPackageInterface env owner
      case exact of
        Right (iface, location) | ml_hi_file location == packagePath witness ->
          pure (Right (iface, witness))
        _ -> pure (Left "selected package interface is unavailable or changed")

resolvePackageGlobalUsing :: PackageCatalogLoader
  -> PackageGlobalResolver
resolvePackageGlobalUsing load identity
  | symbolNamespace identity /= "value" =
      pure (Left (refusal "unsupported external global namespace"))
  | otherwise = do
      let owner = symbolOwner identity
      found <- load owner
      case found of
        Left reason -> pure (Left (refusal reason))
        Right (lookupGlobal, witness) -> do
          selected <- lookupGlobal (mkVarOcc (T.unpack (symbolOccurrence identity)))
          pure $ case selected of
            Succeeded (AnId identifier) -> Right (identifier, witness)
            _ -> Left (refusal "selected package global is absent from loaded interface")
  where
    refusal = packageRefusal identity

packageRefusal :: SymbolIdentity -> String -> String
packageRefusal identity reason = reason ++ ": " ++ T.unpack (symbolUnit identity) ++ ":"
  ++ T.unpack (symbolModule identity) ++ "." ++ T.unpack (symbolOccurrence identity)

-- The interface supplies canonical Names, including known-key bindings.
-- An implicit Id is authenticated by its defining parent declaration; wired
-- parents are authenticated by the exact interface's exported canonical Name.
-- Reconstructing a Name from Module/OccName can mint a different Unique.
canonicalPackageGlobal :: HscEnv -> PackageDeclarationCatalog -> OccName
  -> IO (MaybeErr () TyThing)
canonicalPackageGlobal env catalog wanted = canonicalPackageCandidates env
  (catalogOwner catalog)
  (Map.findWithDefault [] wanted (catalogParents catalog))
  (Map.findWithDefault Map.empty wanted (catalogWiredGlobals catalog)) wanted

-- A standalone recovery lookup scans only its demanded occurrence. It has no
-- certification owner to amortize construction of the complete catalog.
canonicalPackageGlobalOnce :: HscEnv -> Module -> ModIface -> PackageGlobalLookup
canonicalPackageGlobalOnce env owner iface wanted = canonicalPackageCandidates env owner
  [ ifName declaration
  | (_, declaration) <- mi_decls iface
  , nameModule_maybe (ifName declaration) == Just owner
  , nameOccName (ifName declaration) == wanted
      || wanted `elem` ifaceDeclImplicitBndrs declaration ]
  (Map.fromList [(name, thing) | (name, thing) <- packageWiredGlobals owner iface
    , nameOccName name == wanted]) wanted

canonicalPackageCandidates :: HscEnv -> Module -> [Name] -> Map.Map Name TyThing
  -> PackageGlobalLookup
canonicalPackageCandidates env owner declarations wired wanted = do
  parents <- mapM loadCanonical declarations
  let owned name = nameModule_maybe name == Just owner
      declared = Map.fromList
        [ (name, thing)
        | Succeeded parent <- parents
        , thing@(AnId _) <- parent : implicitTyThings parent
        , let name = getName thing
        , owned name, isVarOcc (nameOccName name), nameOccName name == wanted ]
      candidates = Map.union wired declared
  pure $ case Map.elems candidates of
    [thing] -> Succeeded thing
    _ -> Failed ()
  where
    loadCanonical :: Name -> IO (MaybeErr () TyThing)
    loadCanonical name = case wiredInNameTyThing_maybe name of
      Just thing -> pure (Succeeded thing)
      Nothing -> do
        result <- initIfaceLoad env (importDecl name)
        pure $ case result of
          Failed _ -> Failed ()
          Succeeded thing -> Succeeded thing

encodeModule :: Bool -> Bool -> Product -> [(Word, [Encoding], Maybe BS.ByteString)] -> Encoding
encodeModule support typed product groups = array
  [ encodeString (renderProductOrigin (productOrigin product))
  , encodeString (productUnit product), encodeString (productModule product)
  , maybe encodeNull encodeString (productVersion product)
  , encodeString (productSourceSha product)
  , encodeString (productIfaceSha product)
  , if support then encodeNull else encodeString (productBytesSha product)
  , if support then encodeNull else encodeString (productEvidenceSha product)
  , list (\(ordinal, globals, sites) -> array ([encodeWord ordinal, list id globals] ++ [maybe encodeNull encodeBytes sites | typed])) groups
  , list (\(unit, name, sha) -> array [encodeString unit, encodeString name, encodeString sha])
      (productInterfaces product)
  ]

-- | Symbol identity in compiler receipts: an optional parent is null or text.
-- The execution schema has a distinct tagged-option grammar.
encodeReceiptIdentity :: SymbolIdentity -> Encoding
encodeReceiptIdentity identity = array
  [ encodeString (symbolUnit identity), encodeString (symbolModule identity)
  , encodeString (symbolNamespace identity), encodeString (symbolOccurrence identity)
  , maybe encodeNull encodeString (symbolRecordParent identity) ]

encodeRep :: RuntimeRep -> Encoding
encodeRep rep = case rep of
  VoidRep -> named "void" 0
  LiftedRefRep -> named "lifted" 0
  UnliftedRefRep -> named "unlifted" 0
  AddressRep -> named "address" 0
  IntRep bits -> named "int" (fromIntegral bits)
  WordRep bits -> named "word" (fromIntegral bits)
  FloatRep bits -> named "float" (fromIntegral bits)
  where named name width = array [encodeString name, encodeWord width]

encodeSignature :: Signature -> Encoding
encodeSignature signature = array
  [ list encodeRep (signatureArguments signature)
  , case signatureResults signature of
      Returns reps -> array [encodeString "returns", list encodeRep reps]
      NoSuccess -> array [encodeString "no_success", list encodeRep []]
      CallerResult -> array [encodeString "caller_result", list encodeRep []]
  ]

array :: [Encoding] -> Encoding
array fields = encodeListLen (fromIntegral (length fields)) <> fold fields

list :: (a -> Encoding) -> [a] -> Encoding
list encode values = encodeListLen (fromIntegral (length values)) <> foldMap encode values

digest :: BS.ByteString -> T.Text
digest = renderDigest . SHA256.hash

renderDigest :: BS.ByteString -> T.Text
renderDigest bytes = T.pack (concatMap byteHex (BS.unpack bytes))
  where byteHex byte = let rendered = showHex byte "" in
          replicate (2 - length rendered) '0' ++ rendered
