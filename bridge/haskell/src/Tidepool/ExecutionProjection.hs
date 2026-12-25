{-# LANGUAGE BangPatterns #-}
{-# LANGUAGE MagicHash #-}

module Tidepool.ExecutionProjection
  ( ProjectionContext(..), PackageAuthorities, packageProjectionAuthorities
  , ProjectionError(..)
  , projectPrepared
  , projectPreparedTarget
  , omitAbsentArguments
  , projectPreparedTargetWithConstructors
  , ProjectedGroup(..), ProjectedGroupBody(..)
  , projectPreparedModuleGroups, projectPreparedModuleGroupsSelected
  , PreparedHomeSelection, prepareHomeSelection, prepareTargetHomeSelection, homeSelectionContext, homeRecoveryBasis
  , PreparedPackageTarget, PreparedPackageProjection, projectPreparedPackageProjection
  , StaticPackageGraph, packageProjectionGraph
  , packageProjectionGlobals, packageProjectionDemandSeeds, attachPreparedPackageDemand
  , packageTargetDefinitions, packageTargetInterfaces, packageTargetImportedOwners
  , PackageTargetId, packageTargetId, packageTargetName, packageTargetProgram
  , packageTargetProgramBytes, packageTargetProgramDigest, packageTargetConstructors, packageTargetGroups
  , packageTargetImports, packageTargetHomeImports, packageTargetCurrentHomeGroups, packageTargetPriorHomeImports, packageTargetHistoricalHomeImports, packageTargetOriginalImports, packageTargetLocalHomeBindings
  , ProjectedPackageGroup, projectPreparedPackageGroups
  , projectedPackageModule, projectedPackageDefiningVersion, projectedPackageInterfaceSha256, projectedPackageInterfaceBody, projectedPackageEncoding
  , packageTargetYieldSites
  , PreparedModuleProducts, OriginalGroupOmission(..), OriginalGroupOmissionReason(..), omittedSiteRejection
  , projectPreparedModuleProducts, projectOriginalHomeModuleProducts
  , projectOriginalHomeModuleProductDemand, projectSelectedOriginalHomeGroups
  , ProjectedGroupEvidence, projectedGroupWire
  , RawModuleProducts, projectRawOriginalHomeModuleProducts, forceRawModuleProducts
  , OriginalProjectionSnapshot, mergeOriginalProjectionSnapshots, issuedProjectionSnapshot, freezeOriginalProjectionCache, thawOriginalProjectionCache, emptyOriginalProjectionSnapshot
  , OriginalProjectionCache, newOriginalProjectionCache, newOriginalProjectionCacheWithRowOwner, originalProjectionRowOwner, originalProjectionRowRetention
  , inheritOriginalProjectionSnapshot, inheritReboundOriginalProjections, evictOriginalProjectionMatching, projectCachedOriginalHomeModuleProducts
  , lookupCachedOriginalHomeModuleProducts, lookupCachedOriginalWithTops, projectCachedOriginalWithTops
  , IndexedOriginal, indexedOriginalModule, indexedOriginalRaw, indexedOriginalSymbols
  , assembleOriginalProducts, assembleOriginalHomeIndex, extendPrivateHomeIndex, forceHomeNames
  , rawOriginalProductOwner, rawOriginalProductBinders, rawOriginalProductDemands
  , SupportSelection, beginSupportSelection, supportSymbols, extendSupportSelection, finishSupportSelection
  , rawProjectionObservation, observeRawOriginalGroupWork
  , settleOriginalHomeModuleProducts, settleOriginalHomeModuleProductsWithoutOwners
  , SettledModuleGroups, settledModuleProductRows, encodeSettledModuleProduct
  , preparedModuleProductOutcomes, preparedModuleProductEncodings, preparedModuleProductOmissions, preparedModuleProductConstructors, preparedModuleProductYieldSites, preparedModuleProductGroupMetadata, preparedModuleProductReplyWork
  , closeUnavailableOriginalGroups, closeUnavailableOriginalModules
  , PreparedProjection
  , prepareProjection
  , prepareProjectionWithReachability
  , prepareComponentProjectionWithReachability
  , projectSelected
  , projectSelectedWithHostBindings
  , PreparedCandidate, projectSelectedCandidateWithHostBindings
  , candidateGlobals, finalizePreparedCandidate
  , preparedTopIdentities, preparedTopIdentityBindings
  , preparedTargetReferences
  , ReferenceFact(..)
  , preparedModuleRecoveryFacts, preparedUnitRecoveryFacts, preparedModuleReferenceFacts
  , combinePreparedTargetReferences
  , preparedModuleReachFacts
  , preparedSeedUniques
  , PreparedHomeIndex, prepareHomeIndex, indexedHomeNames, indexedHomeModules, indexedPreparedSeedUniques
  , preparedRootIdentity, forceSymbol
  , PreparedReachability(..)
  , emptyPreparedReachability
  , admitReachFacts, closedPackageReach, attachPackageReach
  , PreparedReachUpdate(..), PreparedReachAdvance, preparedReachabilityAfter, updatePreparedReachability
  , PreparedReferenceWorklist, emptyPreparedReferenceWorklist
  , discoverPreparedReferences
  , topBinders
  , projectLiteralAtomForTest
  , assignTopIdentitySpellings
  , resolveTextPackageUnit
  , TextUnitAuthority(..)
  ) where

import Control.Exception (evaluate, throwIO)
import Data.Unique qualified as Issuance
import Control.Concurrent.MVar (MVar, newMVar, readMVar, modifyMVar, modifyMVar_)
import Control.Monad (foldM, forM, forM_, unless, when, zipWithM)
import Control.Monad.Except (ExceptT, liftEither, runExceptT, throwError)
import Control.Monad.State.Strict
import Data.Bits (shiftR)
import Tidepool.ArtifactBytes (ArtifactBytes, artifactBytes, artifactDigestBytes)
import Codec.CBOR.Write (toStrictByteString)
import Codec.CBOR.Encoding qualified as CBOR
import Crypto.Hash.SHA256 qualified as SHA256
import Data.ByteString qualified as BS
import Data.IntMap.Strict qualified as IntMap
import Data.IntMap.Lazy qualified as LazyIntMap
import Data.List.NonEmpty qualified as NE
import Data.List (mapAccumL, partition)
import Data.Foldable (find, toList)
import Data.Sequence (Seq, (|>))
import Data.Sequence qualified as Seq
import Data.Maybe (fromMaybe, isJust, isNothing, listToMaybe, mapMaybe)
import Tidepool.PreparedBuiltins
  ( DeferredFunction(..), deferredFunction, wiredInErrorKind, nullaryWorkerConstructor )
import Tidepool.ExactScope (ExactInputOwner, WorldOriginalReference, lookupModuleRowDonor, publishModuleRowDonor, moduleRowRetention)
import Tidepool.StageNativeInventory
  ( StageNativeInputBasis, HomeModuleProjectionScope, NativeInventoryError(..), basisOriginalBindings
  , homeModuleProjectionScope, homeProjectionKeepsGroup, HomeProjection(..), homeProjectionMode
  , TargetProjectionScope, privateTargetEntries, targetLocalBinders, targetOriginalBindings
  , OriginalDemandSeed(..), OriginalExternalDemand, originalExternalHomeGroups, originalExternalHomeImports
  , originalExternalPriorHomeGroups, originalExternalHistoricalHomeImports )
import Tidepool.OriginalProductRoots (PriorHomeGroup)
import Data.Map.Strict (Map)
import Data.Map.Strict qualified as Map
import Data.Set (Set)
import Data.Set qualified as Set
import Data.Text (Text)
import Data.Text qualified as Text
import Data.Text.Encoding qualified as TextEncoding
import Data.Word (Word, Word32, Word64, Word8)
import GHC.Builtin.PrimOps (PrimOp(..), PrimCall(..), primOpOcc)
import GHC.Builtin.Types (doubleDataCon, intDataCon, intTy, promotedConsDataCon, promotedNilDataCon)
import GHC.Core (AltCon(..))
import GHC.Core.DataCon
  ( DataCon, dataConName, dataConTheta, dataConOrigArgTys, dataConRepArgTys, dataConRepArity
  , dataConTag, dataConTyCon, dataConOrigResTy, dataConImplBangs, HsImplBang(..)
  , isMarkedStrict, isUnboxedTupleDataCon )
import GHC.Core.TyCo.Rep (Scaled(..), Type(..))
import GHC.Core.TyCo.FVs (tyCoVarsOfType)
import GHC.Core.Type (splitForAllTyCoVars, splitFunTys, splitTyConApp_maybe)
import GHC.Core.TyCo.Compare (eqType)
import GHC.Core.TyCon qualified as GHC
import GHC.Data.FastString (fsLit, unpackFS)
import GHC.Driver.Env.Types (HscEnv, hsc_unit_env)
import GHC.Driver.Env (hsc_all_home_unit_ids)
import GHC.Float (castDoubleToWord64, castFloatToWord32)
import GHC.Exts (isTrue#, reallyUnsafePtrEquality#)
import GHC.Stg.Syntax
import GHC.Stg.Syntax qualified as Stg
import GHC.StgToCmm.Closure (importedIdLFInfo)
import GHC.StgToCmm.Types (LambdaFormInfo(..))
import GHC.Tc.Utils.TcType (tcSplitSigmaTy)
import GHC.Types.Demand (splitDmdSig)
import GHC.Types.Literal (LitNumType(..), Literal(..), literalType)
import GHC.Types.Id (idDmdSig, isDeadEndId, isDataConWorkId_maybe)
import GHC.Types.ForeignCall qualified as Foreign
import GHC.Types.Name (Name, isExternalName, nameModule_maybe, nameOccName)
import GHC.Types.Name.Occurrence (occNameString)
import GHC.Types.RepType
  (typePrimRep_maybe, runtimeRepPrimRep_maybe, dataConRuntimeRepStrictness, unwrapType)
import GHC.Types.Unique.Set (UniqSet, addListToUniqSet, addOneToUniqSet, disjointUniqSets, elementOfUniqSet, emptyUniqSet, intersectUniqSets, minusUniqSet, mkUniqSet, nonDetEltsUniqSet, unionUniqSets)
import GHC.Types.Unique (Unique, getKey, getUnique)
import GHC.Types.Unique.FM
  (UniqFM, addToUFM, emptyUFM, listToUFM, lookupUFM, lookupUFM_Directly, minusUFM, plusUFM)
import GHC.Types.Var (Id, varName, varType, varUnique)
import GHC.Types.Var.Env (VarEnv, emptyVarEnv, extendVarEnv, lookupVarEnv)
import GHC.Types.Var.Set (dVarSetElems, isEmptyVarSet)
import GHC.Unit.Env (ue_units)
import GHC.Unit.Info (PackageName(..))
import GHC.Unit.Module (ModuleName, mkModule, mkModuleName, moduleName, moduleNameString, moduleUnit)
import GHC.Unit.Module.ModIface (ModIface, mi_module)
import GHC.Unit.Finder (FindResult(..), findImportedModule)
import GHC.Types.PkgQual (PkgQual(OtherPkg))
import GHC.Unit.State (lookupPackageName)
import GHC.Unit.Types (Module, Unit, UnitId, stringToUnit, toUnitId, unitString)
import GHC.Utils.Outputable (ppr, showSDocUnsafe)
import Tidepool.ExecutionIR (topBindingReferences)
import System.Environment (lookupEnv)
import Tidepool.Timing (readTimingEnabled, timeModuleDetailPhase, emitModuleCounts, emitCount
  , ProjectionObservation, newProjectionObservation, ReuseContext, OriginalGroupWork(..), emitOriginalGroupWork)
import Tidepool.ExecutionEncode
  (encodeWireProgram, ModuleProductEncoding, ModuleProductGroups(..), prepareModuleProductEncodingFromGroups, retainModuleProductDonor, reuseModuleProductDonor, ProjectedGroupEncoding, prepareProjectedGroupEncoding, projectedGroupEncodingInput, projectedGroupEncodingBytes, encodeTypeIdentity)
import Tidepool.ExecutionSchema
import Tidepool.ExecutionSchema qualified as Schema
import Tidepool.PreparedFacts
  ( PreparedFacts(..), extractPreparedFacts, ReferenceFact(..), individualTops
  , PreparedReferenceGroups, preparedReferenceGroups )
import Tidepool.Identity (nameSymbolWithFallback)
import Tidepool.ConstructorIdentity (ResolverCensus(..), censusIssuedResolvers, IdentityResolver, unionIdentityResolvers, resolveTypeIdentity, ResolvedTypeIdentity, resolvedTypeIdentity, resolveTypeIdentityEvidence, TypeIdentityFailure, IssuedConstructor, issuedDataCon, issuedConstructorIdentity, issuedConstructorHostId, issuedIdentityResolver, issueConstructor, issueConstructorWithFamily)
import Tidepool.FatIface (fatOriginalOwner, fatOriginalFingerprints)
import Tidepool.PreparedStg
  ( PreparedModule, PreparedCoverage(..), pmModule, pmCoverage, pmHasOriginalRoster, pmBindings
  , ReboundOriginal, reboundOriginalBodies
  , pmIdentityResolver, pmTypeGraph, pmPreparedSites, pmSiteRejections, pmRequestSiteTyCon, pmStableTopSpellings, pmOriginalTopNames
  , preparedBindingsWithOrdinals, preparedBindingGroups, emptyPreparedBindingView, filterPreparedBindings, preparedRejectsIntrinsic, preparedExpectedEntry
  , pmHomeUnit, validateHomeUnits
  , PreparedUnit, preparedUnitReferences, preparedUnitModule, preparedComponentUnits
  , PreparedBodySnapshot, preparedOriginalAllocations, PreparedBodyCache, preparedUnitProjections, retainPreparedUnitProjections, preparedUsesSiteAuthority
  , PreparedComponents, preparedComponentModules, preparedComponentVersion, preparedComponentInterfaceBody )
import Tidepool.PreparedStg.Internal (PackageGroupDonor(..), PackageAuthorities(..), PackageSymbolUse(..))
import Tidepool.PreparedSites (SiteRejection(..))
import Tidepool.PreparedSites (PreparedSite(..), requestReplyIndex)
import Tidepool.EffectSchema qualified as Effect
import Tidepool.TypePolicy qualified as TypePolicy
import Tidepool.PreparedFormatting
  (FormattingAuthority, FormattingSpec(..), FormattingIntrinsic(..), classifyFormatting)
import Tidepool.PreparedTime (TimeAuthority, TimeSpec(..), classifyTime)
import Tidepool.HostBindingAuthority
  ( HostBindingRepresentation, hostBindingRepresentationConstructors
  , hostBindingRepresentationJsonAuthority )
import Tidepool.PreparedJson
  ( JsonAuthority, JsonSpec(..), classifyJson, jsonAuthorityLayout, jsonAuthorityModules, jsonValueLayoutForType )
import System.Mem.StableName (StableName, makeStableName, hashStableName)

data ProjectionContext = ProjectionContext
  { projectionProfile :: Text
  , projectionToolchain :: Text
  , projectionTarget :: TargetDescriptor
  , projectionRetainedGenerations :: Map SymbolIdentity Word64
  -- Exact native originals admitted for this compiler batch; source imports
  -- carry no retained generation.
  , projectionCurrentOriginals :: Map Name SymbolIdentity
  , projectionEntry :: SymbolIdentity
  -- | Additional tops seeded into reachability beside 'projectionEntry'
  -- (a turn's resume entry). Optional: an absent root is not an error;
  -- the consumer checks the artifact for the entries it needs.
  , projectionAuxiliaryRoots :: [SymbolIdentity]
  , projectionFormattingAuthority :: Maybe FormattingAuthority
  , projectionTimeAuthority :: Maybe TimeAuthority
  , projectionJsonAuthority :: Maybe JsonAuthority
  -- | Missing authority rejects text's kernel, not unrelated projection.
  , projectionTextUnit :: Maybe TextUnitAuthority
  } deriving stock (Eq)

data ProjectionError
  = UnsupportedPreparedShape Text
  | NativeInventoryProjectionError NativeInventoryError
  | InvalidPreparedIdentity Text
  | InvalidPreparedRepresentation Text
  | InvalidPreparedLayout Text
  | MissingPreparedEntry SymbolIdentity
  | MissingPreparedTop SymbolIdentity
  | UnboundPreparedInternal Text
  | DeferredFunctionSignatureMismatch SymbolIdentity Signature (Maybe Signature)
  | UnsupportedPrimitiveCall Text Signature
  | UnsupportedForeignCall Text Signature
  | UnavailableOriginalHomeDependencies [SymbolIdentity]
  | UnelaboratedCompilerIntrinsic SymbolIdentity
  | RecoveredEntryContractMismatch SymbolIdentity
      (Maybe Signature) Bool (Maybe Signature) Bool
  -- | A typed site in a reachable top cannot carry concrete evidence. This
  -- is a source error, reported with the compiler's own guidance.
  | RejectedTypedSite Text
  | ConstructorIdentityIssuanceFailure TypeIdentityFailure
  | TypeEvidenceIssuanceFailure TypePolicy.TypeGraphError
  deriving stock (Eq, Show)

data ProjectionPurpose
  = ExecutableTarget
  | OriginalHomeProduct HomeModuleProjectionScope (Module -> Bool)

data EntryContractAdmission = FinalEntryContracts | DeferredEntryContracts

-- Import classification applies only after resolving a symbol through topSymbols.
-- Whole-program projection retains its selected current originals; an original
-- group keeps its complete local binder set and imports other resolved tops.
data PreparedTopScope
  = WholeProgramScope (Set SymbolIdentity) (Map SymbolIdentity ProjectedGroup)
  | OriginalGroupScope (Set SymbolIdentity)

importsResolvedTop :: PreparedTopScope -> SymbolIdentity -> Bool
importsResolvedTop (WholeProgramScope originals packages) symbol =
  symbol `Set.member` originals || symbol `Map.member` packages
importsResolvedTop (OriginalGroupScope local) symbol = symbol `Set.notMember` local

data PState = PState
  { nextValue :: Word32, nextJoin :: Word32
  , values :: VarEnv ValueId, joins :: VarEnv (JoinId, [RuntimeRep])
  , entryArities :: VarEnv Int
  , topSymbols :: VarEnv SymbolIdentity, topValues :: Map SymbolIdentity ValueId
  , implicitTops :: [TopBinding]
  , implicitValues :: Map SymbolIdentity ValueId
  -- Tables retain first-encounter order; each ID is its declaration position.
  -- Lookup indexes and counters share the projection's representation rollback.
  , nextGlobal :: !Word32, nextConstructor :: !Word32
  , nextOperation :: !Word32, nextSignature :: !Word32
  , globals :: VarEnv GlobalId, globalDecls :: Seq GlobalDecl
  , identityResolver :: IdentityResolver
  , typeIdentityCache :: Map Name ResolvedTypeIdentity
  , constructors :: Seq (IssuedConstructor, ConstructorId), constructorDecls :: Seq ConstructorDecl
  , constructorHostIndex :: Map Word64 ConstructorIdentity
  , constructorIndex :: Map ConstructorIdentity (ConstructorId, ConstructorDecl)
  , operations :: Map (Schema.OperationIdentity, SignatureId) OperationId
  , operationDecls :: Seq OperationDecl
  , signatures :: Seq Signature
  , signatureIndex :: Map ([RuntimeRep], ResultContract) SignatureId
  , target :: TargetDescriptor
  , retainedGenerations :: Map SymbolIdentity Word64
  , homeModules :: Set (Text, Text)
  , formattingAuthority :: Maybe FormattingAuthority
  , timeAuthority :: Maybe TimeAuthority
  , jsonAuthority :: Maybe JsonAuthority
  , textUnit :: Maybe TextUnitAuthority
  , topScope :: PreparedTopScope
  , projectionPurpose :: ProjectionPurpose
  , entryContractAdmission :: EntryContractAdmission
  , entryContractFailures :: [ProjectionError]
  , originalTypeUses :: ![OriginalTypeUse]
  }

type P a = StateT PState (Either ProjectionError) a

-- | text's C kernels admitted as prepared intrinsics, with their exact ABI.
-- The Rust recognizer (`tidepool/codegen/src/prepared_program/text_search.rs`)
-- accepts exactly these signatures.
textKernels :: [(String, Signature)]
textKernels =
  [ ("_hs_text_memchr", Signature
      [UnliftedRefRep, WordRep 64, WordRep 64, WordRep 8, VoidRep] (Returns [IntRep 64]))
  , ("_hs_text_measure_off", Signature
      [UnliftedRefRep, WordRep 64, WordRep 64, WordRep 64, VoidRep] (Returns [IntRep 64]))
  , ("_hs_text_reverse", Signature
      [UnliftedRefRep, UnliftedRefRep, WordRep 64, WordRep 64, VoidRep] (Returns []))
  ]

-- | Authority is a compiler-resolved unit, never a package-name prefix.
newtype TextUnitAuthority = TextUnitAuthority Unit deriving stock (Eq)

instance Show TextUnitAuthority where
  show (TextUnitAuthority unit) = unitString unit

-- | Resolve the text package selected by GHC's unit database, then ask its
-- module finder for the kernel's provider in that exact package. The explicit
-- package qualifier excludes home-module shadows. Failure grants no authority.
resolveTextPackageUnit :: HscEnv -> IO (Maybe TextUnitAuthority)
resolveTextPackageUnit hscEnv =
  case lookupPackageName (ue_units (hsc_unit_env hscEnv)) (PackageName (fsLit "text")) of
    Nothing -> pure Nothing
    Just selected -> do
      found <- findImportedModule hscEnv (mkModuleName "Data.Text.Internal.Search")
        (OtherPkg selected)
      pure $ case found of
        Found _ owner -> Just (TextUnitAuthority (moduleUnit owner))
        _ -> Nothing

-- | Narrow test seam for GHC literals which cannot be written in source Haskell.
projectLiteralAtomForTest :: TargetDescriptor -> Literal -> Either ProjectionError Atom
projectLiteralAtomForTest machine literal = evalStateT (projectLiteralAtom literal)
  (PState 0 0 emptyVarEnv emptyVarEnv emptyVarEnv emptyVarEnv Map.empty [] Map.empty
    0 0 0 0 emptyVarEnv Seq.empty (unionIdentityResolvers []) Map.empty Seq.empty Seq.empty Map.empty Map.empty Map.empty Seq.empty Seq.empty Map.empty
    machine Map.empty Set.empty Nothing Nothing Nothing Nothing (WholeProgramScope Set.empty Map.empty) ExecutableTarget FinalEntryContracts [] [])

projectPrepared :: ProjectionContext -> [PreparedModule] -> Either ProjectionError WireProgram
projectPrepared _ [] = Left (UnsupportedPreparedShape "execution program has no modules")
projectPrepared context modules =
  fst <$> projectPreparedWithTopSymbols context modules (buildTopIdentityMap modules)

-- Preserve the original STG position before retained tops are removed. A
-- recursive group is projected as one indivisible unit, with its own tables.
projectPreparedModuleGroups :: ProjectionContext -> PreparedModule
  -> Either ProjectionError [ProjectedGroup]
projectPreparedModuleGroups context prepared =
  projectPreparedModuleGroupsSelected context prepared Nothing

-- One compilation owns these outcomes for package closure and original-product
-- publication. Original groups retain their own projection result and ordinal;
-- executable-target products preserve the all-or-nothing result.
data OriginalGroupOmissionReason
  = ProjectionFailed ProjectionError
  | DependsOnUnavailable [SymbolIdentity]
  deriving stock (Eq, Show)

data OriginalGroupOmission = OriginalGroupOmission
  { omittedOriginalOrdinal :: Word32
  , omittedOriginalBinders :: [SymbolIdentity]
  , omittedOriginalReason :: OriginalGroupOmissionReason
  } deriving stock (Eq, Show)

-- Case heads and primitive expansions can consume type identities even
-- without issuing a constructor. Keep the observations, never the resolver.
data OriginalTypeUse = OriginalTypeUse !GHC.TyCon !TypeIdentity

-- The wire arena and its compiler provenance are one lowering result. Neither
-- caching nor dependency settlement can retain one without the other.
data ProjectedGroupEvidence = ProjectedGroupEvidence
  { projectedGroupEncoding :: ProjectedGroupEncoding
  , projectedGroupConstructors :: [IssuedConstructor]
  , projectedGroupYieldSites :: [Effect.YieldSite]
  , projectedGroupReplyWork :: ReplyWork
  , projectedGroupTypeUses :: ![OriginalTypeUse]
  }

data ReplyWork = ReplyWork { replyGraphsBuilt :: !Int, replyGraphsReused :: !Int }

replyWorkCounts :: [ProjectedGroupEvidence] -> (Int, Int)
replyWorkCounts groups = (replyGraphsBuilt work, replyGraphsReused work)
 where work = mconcat (map projectedGroupReplyWork groups)

instance Semigroup ReplyWork where
  ReplyWork built reused <> ReplyWork built' reused' =
    ReplyWork (built + built') (reused + reused')

instance Monoid ReplyWork where
  mempty = ReplyWork 0 0

projectedGroupWire :: ProjectedGroupEvidence -> ProjectedGroup
projectedGroupWire = projectedGroupEncodingInput . projectedGroupEncoding

newtype PreparedModuleProducts = PreparedModuleProducts
  [(Module, Either ProjectionError [ProjectedGroupEvidence], [OriginalGroupOmission], Maybe RawModuleProducts)]

projectPreparedModuleProducts :: ProjectionContext -> [PreparedModule] -> PreparedModuleProducts
projectPreparedModuleProducts context modules = PreparedModuleProducts
  [(pmModule prepared, project prepared, [], Nothing) | prepared <- modules]
  where
    project prepared = do
      requireWholeOwner prepared
      traverse (\(_,_,result) -> result)
        (projectPreparedModuleGroupResultsFor ExecutableTarget context prepared Nothing)

requireWholeOwner :: PreparedModule -> Either ProjectionError ()
requireWholeOwner prepared = when (isJust (pmHomeUnit prepared)) $
  Left (InvalidPreparedRepresentation "a HOME component cannot issue a complete module")

-- Whole HOME requests require complete source coverage. Selected requests
-- can instead use the defining compiler's unfiltered component rosters.
projectOriginalHomeModuleProducts :: StageNativeInputBasis -> HscEnv -> Map ModuleName ModIface
  -> ProjectionContext -> Set SymbolIdentity -> [PreparedModule]
  -> PreparedModuleProducts
projectOriginalHomeModuleProducts basis env interfaces context externalBinders modules =
  fst (projectOriginalHomeModuleProductDemand basis env interfaces context externalBinders modules)

-- Actual projected home globals request defining code. Canonical interfaces,
-- lexical imports and type requirements do not supply original native groups.
projectOriginalHomeModuleProductDemand :: StageNativeInputBasis -> HscEnv -> Map ModuleName ModIface
  -> ProjectionContext -> Set SymbolIdentity -> [PreparedModule]
  -> (PreparedModuleProducts, Set SymbolIdentity)
projectOriginalHomeModuleProductDemand basis env interfaces context externalBinders modules =
  settleOriginalHomeModuleProducts env externalBinders
    (map (projectRawOriginalHomeModuleProducts basis env interfaces context) modules)

-- Independent lowering retains each group's original ordinal and failure.
-- Missing owners remain demands until the compiler worklist has settled.
-- The optional observation belongs to this exact result only. It is outside
-- the semantic record, never compared by cache admission and never serialized.
data RawModuleProducts = RawModuleProducts RawModuleSemantics (Maybe ProjectionObservation)

data OriginalCoverage = WholeOriginal | SelectedOriginal

data RawModuleSemantics
  = OriginalModuleSemantics OriginalCoverage Module
      [(Word32, [SymbolIdentity], Either ProjectionError ProjectedGroupEvidence)]
  | RejectedOriginalModule Module ProjectionError
  | ExecutableModuleSemantics Module (Either ProjectionError [ProjectedGroupEvidence])

rawOriginalProductOwner :: RawModuleProducts -> Module
rawOriginalProductOwner (RawModuleProducts semantics _) = case semantics of
  OriginalModuleSemantics _ owner _ -> owner
  RejectedOriginalModule owner _ -> owner
  ExecutableModuleSemantics owner _ -> owner

rawOriginalProductGroups :: RawModuleProducts
  -> Maybe [(Word32, [SymbolIdentity], Either ProjectionError ProjectedGroupEvidence)]
rawOriginalProductGroups (RawModuleProducts semantics _) = case semantics of
  OriginalModuleSemantics _ _ groups -> Just groups
  RejectedOriginalModule _ _ -> Nothing
  ExecutableModuleSemantics _ _ -> Nothing

rawProjectionObservation :: RawModuleProducts -> Maybe ProjectionObservation
rawProjectionObservation (RawModuleProducts _ observation) = observation

observeRawOriginalGroupWork :: Bool -> Maybe ReuseContext -> OriginalGroupWork
  -> RawModuleProducts -> IO ()
observeRawOriginalGroupWork False _ _ _ = pure ()
observeRawOriginalGroupWork True context stage raw = case rawOriginalProductGroups raw of
  Nothing -> pure ()
  Just groups -> emitOriginalGroupWork True context stage
    (unitString (moduleUnit owner)) (moduleNameString (moduleName owner))
    (rawProjectionObservation raw) [ordinal | (ordinal,_,Right _) <- groups]
    [ordinal | (ordinal,_,Left _) <- groups] Nothing Nothing
  where owner = rawOriginalProductOwner raw


-- Raw facts retain exact prepared compiler objects and projection authority.
-- Home-unit classification and interface ownership also affect projection;
-- neither a nominal owner nor a request identifier admits a hit.
data OriginalProjectionEntry
  = OriginalProjectionEntry !(StableName PreparedModule) !OriginalStructure
      ProjectionContext (Set UnitId) Bool !(Either NativeInventoryError HomeProjection) OriginalProjectionResult
  | ReboundStructure !(StableName PreparedModule) !OriginalStructure

entryStructure :: OriginalProjectionEntry -> (StableName PreparedModule, OriginalStructure)
entryStructure (OriginalProjectionEntry body structure _ _ _ _ _) = (body,structure)
entryStructure (ReboundStructure body structure) = (body,structure)

-- Unconsumed sibling offers cannot become the receiver's own evidence.
isReboundOffer :: OriginalProjectionEntry -> Bool
isReboundOffer ReboundStructure{} = True
isReboundOffer (OriginalProjectionEntry _ _ _ _ _ _ SiblingProjection{}) = True
isReboundOffer _ = False

-- A transfer can supply some groups without deciding the receiver's
-- eligibility, missing groups, or failures. Only a complete projection can
-- satisfy a subsequent lookup by the native completion worklist.
type ReboundGroups = Map Word32 ([SymbolIdentity], ProjectedGroupEvidence)

availableGroups :: ReboundGroups -> [SupportGroup]
availableGroups groups = [(ordinal,binders,Right evidence)
  | (ordinal,(binders,evidence)) <- Map.toAscList groups]

data OriginalProjectionResult
  = CompleteProjection RawModuleProducts
  | SiblingProjection !ReboundGroups
  | SupportProjection !ReboundGroups

-- There is no preference between different allocations. Preserve the order
-- of evidence for one allocation without walking every other component of
-- the owner when replacing a row. A hash never establishes identity.
type ProjectionBucket = Seq OriginalProjectionEntry
type OriginalProjectionAlternatives = IntMap.IntMap ProjectionBucket

projectionCandidates :: StableName PreparedModule -> OriginalProjectionAlternatives
  -> [OriginalProjectionEntry]
projectionCandidates token entries =
  [entry | entry <- toList (IntMap.findWithDefault Seq.empty (hashStableName token) entries)
         , fst (entryStructure entry) == token]

sameOriginalProjectionKey :: OriginalProjectionEntry -> OriginalProjectionEntry -> Bool
sameOriginalProjectionKey
    (OriginalProjectionEntry body _ context homes interface eligibility _)
    (OriginalProjectionEntry oldBody _ oldContext oldHomes oldInterface oldEligibility _) =
  body == oldBody && context == oldContext && homes == oldHomes && interface == oldInterface
    && eligibility == oldEligibility
sameOriginalProjectionKey (ReboundStructure body _) (ReboundStructure oldBody _) = body == oldBody
sameOriginalProjectionKey _ _ = False

-- Stable-name hashes narrow physical candidates only. Collisions still check
-- the complete physical, source-selection and projection-authority key.
singletonOriginalProjection :: OriginalProjectionEntry -> OriginalProjectionAlternatives
singletonOriginalProjection entry = case entry of
  ReboundStructure{} -> singleton
  OriginalProjectionEntry _ _ context homes interface eligibility _ ->
    homes `seq` interface `seq` eligibility `seq`
      projectionCurrentOriginals context `seq` projectionRetainedGenerations context `seq`
      length (projectionAuxiliaryRoots context) `seq` singleton
  where
    singleton = IntMap.singleton (hashStableName (fst (entryStructure entry))) (Seq.singleton entry)

preferProjectionBucket :: ProjectionBucket -> ProjectionBucket -> ProjectionBucket
preferProjectionBucket earlier later =
  earlier Seq.>< Seq.filter (\row -> not (any (sameOriginalProjectionKey row) earlier)) later

mergeOriginalProjectionAlternatives :: OriginalProjectionAlternatives
  -> OriginalProjectionAlternatives -> OriginalProjectionAlternatives
mergeOriginalProjectionAlternatives = IntMap.unionWith preferProjectionBucket

nonemptyBucket :: ProjectionBucket -> Maybe ProjectionBucket
nonemptyBucket entries | Seq.null entries = Nothing
                       | otherwise = Just entries

-- Only the compiler universe may offer retention. A standalone projection
-- without that owner encodes literally. Snapshots share the owner's bounded
-- store without nesting or retaining historical donors.
data OriginalProjectionCache = OriginalProjectionCache !(Maybe ExactInputOwner) !(MVar (Map Module OriginalProjectionAlternatives))
data OriginalProjectionSnapshot = OriginalProjectionSnapshot !(Maybe ExactInputOwner) !(Map Module OriginalProjectionAlternatives)

newOriginalProjectionCacheWithRowOwner :: ExactInputOwner -> IO OriginalProjectionCache
newOriginalProjectionCacheWithRowOwner inputs = OriginalProjectionCache (Just inputs) <$> newMVar Map.empty

newOriginalProjectionCache :: IO OriginalProjectionCache
newOriginalProjectionCache = OriginalProjectionCache Nothing <$> newMVar Map.empty

originalProjectionRowOwner :: OriginalProjectionCache -> Maybe ExactInputOwner
originalProjectionRowOwner (OriginalProjectionCache owner _) = owner

originalProjectionRowRetention :: OriginalProjectionCache -> IO (Int,Integer,Integer)
originalProjectionRowRetention (OriginalProjectionCache owner _) = maybe (pure (0,0,0)) moduleRowRetention owner

freezeOriginalProjectionCache :: OriginalProjectionCache -> IO OriginalProjectionSnapshot
freezeOriginalProjectionCache (OriginalProjectionCache store ref) = OriginalProjectionSnapshot store <$> readMVar ref

thawOriginalProjectionCache :: OriginalProjectionSnapshot -> IO OriginalProjectionCache
thawOriginalProjectionCache (OriginalProjectionSnapshot store entries) = OriginalProjectionCache store <$> newMVar entries

emptyOriginalProjectionSnapshot :: OriginalProjectionSnapshot -> OriginalProjectionSnapshot
emptyOriginalProjectionSnapshot (OriginalProjectionSnapshot store _) = OriginalProjectionSnapshot store Map.empty

-- A completed source owns its whole ModuleProducts separately from prepared
-- components. Keep only allocations the owner can actually reissue. Rebound
-- offers are private to the current attempt until a group is consumed.
issuedProjectionSnapshot :: Module -> [StableName PreparedModule] -> PreparedBodySnapshot
  -> OriginalProjectionSnapshot -> OriginalProjectionSnapshot
issuedProjectionSnapshot owner products bodies (OriginalProjectionSnapshot store entries) =
  OriginalProjectionSnapshot store $ case Map.lookup owner entries of
    Just known | all (all issued) known -> Map.singleton owner known
               | otherwise -> case IntMap.mapMaybe (nonemptyBucket . Seq.filter issued) known of
                   retained | IntMap.null retained -> Map.empty
                            | otherwise -> Map.singleton owner retained
    Nothing -> Map.empty
  where
    allocations = products ++ preparedOriginalAllocations bodies owner
    buckets = IntMap.fromListWith (++) [(hashStableName token,[token]) | token <- allocations]
    issued row = not (isReboundOffer row) && token `elem` IntMap.findWithDefault [] (hashStableName token) buckets
      where token = fst (entryStructure row)

-- Thaw unions already issued slices. When the same owner joins concurrent
-- completions, the owner reselects its surviving allocations after this join.
mergeOriginalProjectionSnapshots :: OriginalProjectionSnapshot -> OriginalProjectionSnapshot -> OriginalProjectionSnapshot
mergeOriginalProjectionSnapshots (OriginalProjectionSnapshot store known) (OriginalProjectionSnapshot _ incoming) =
  OriginalProjectionSnapshot store (Map.unionWith (IntMap.unionWith combineRows) known incoming)
  where
    -- Concurrent lanes may reach disjoint ordinals under the very same
    -- allocation and projection authority. Preserve both sets of results.
    combineRows earlier later = preferProjectionBucket (foldl' append Seq.empty earlier) later
      where
        append acc row = let !issued = grow row in acc |> issued
        grow row@(OriginalProjectionEntry token structure context homes iface eligibility result) =
          case find (sameOriginalProjectionKey row) later of
            Just (OriginalProjectionEntry _ _ _ _ _ _ incomingResult) ->
              let !grown = combine result incomingResult
              in OriginalProjectionEntry token structure context homes iface eligibility grown
            _ -> row
        grow row = row
    combine (SupportProjection old) (SupportProjection new) = SupportProjection $! Map.union old new
    combine old@CompleteProjection{} _ = old
    combine _ current = current

inheritOriginalProjectionSnapshot :: OriginalProjectionCache -> OriginalProjectionSnapshot -> Module -> IO Int
inheritOriginalProjectionSnapshot (OriginalProjectionCache _ target) (OriginalProjectionSnapshot _ entries) owner =
  inheritProjectionAlternatives target owner (Map.findWithDefault IntMap.empty owner entries)

-- A new resolver means a new prepared object. Only the exact verified
-- transfer may reissue evidence for its immutable encoded groups. The ordinary
-- lookup still checks native eligibility and the full current projection key.
inheritReboundOriginalProjections :: OriginalProjectionCache -> OriginalProjectionSnapshot
  -> ReboundOriginal -> IO Int
inheritReboundOriginalProjections (OriginalProjectionCache _ target) (OriginalProjectionSnapshot _ entries) rebound = do
  let (source,prepared) = reboundOriginalBodies rebound
      owner = pmModule prepared
      known = Map.findWithDefault IntMap.empty owner entries
      resolver = pmIdentityResolver prepared
      sameType (OriginalTypeUse tc expected) = resolveTypeIdentity resolver tc == Right expected
      reissue old = case issueConstructor resolver (issuedDataCon old) of
        Right fresh | issuedConstructorIdentity fresh == issuedConstructorIdentity old
          && issuedConstructorHostId fresh == issuedConstructorHostId old -> Just fresh
        _ -> Nothing
      -- A site's module evidence plan and a reply graph each have their own
      -- nominal observations. Keep those and all failures on the fresh path.
      group (ordinal,binders,Right evidence)
        | null (projectedGroupYieldSites evidence)
        , null (projectedConstructorReplies (projectedBody (projectedGroupWire evidence)))
        , all sameType (projectedGroupTypeUses evidence) = do
            constructors' <- traverse reissue (projectedGroupConstructors evidence)
            let accepted = evidence {projectedGroupConstructors=constructors'}
            accepted `seq` pure (ordinal,(binders,accepted))
      group _ = Nothing
      -- Only a locally issued result can donate. A structural offer never
      -- forwards an earlier receiver's unconsumed projections or failures.
      donorGroups (CompleteProjection (RawModuleProducts (OriginalModuleSemantics WholeOriginal issued groups) _))
        | issued == owner = groups
      donorGroups (SupportProjection saved) = availableGroups saved
      donorGroups _ = []
      donors = filter (not . isReboundOffer) (projectionCandidates source known)
  identity <- evaluate prepared >>= makeStableName
  let offers =
        [singletonOriginalProjection (OriginalProjectionEntry identity structure context homes True
            (Right projection) (SiblingProjection checked))
        | null (pmPreparedSites prepared)
        , OriginalProjectionEntry _ structure context homes True (Right projection) result <- donors
        , let checked = Map.fromList (mapMaybe group (donorGroups result)), not (Map.null checked)]
  case offers of
    [] -> do
      forM_ (listToMaybe donors) $ \entry -> do
        enabled <- readTimingEnabled
        emitCount enabled "original_structure_only_offers" 1
        let (_,structure) = entryStructure entry
        _ <- inheritProjectionAlternatives target owner
          (singletonOriginalProjection (ReboundStructure identity structure))
        pure ()
      pure 0
    _ -> inheritProjectionAlternatives target owner
      (foldr mergeOriginalProjectionAlternatives IntMap.empty offers)

inheritProjectionAlternatives :: MVar (Map Module OriginalProjectionAlternatives) -> Module
  -> OriginalProjectionAlternatives -> IO Int
inheritProjectionAlternatives target owner incoming = do
  _ <- evaluate (IntMap.size incoming)
  modifyMVar target $ \current -> do
    let existing = Map.findWithDefault IntMap.empty owner current
        combined = mergeOriginalProjectionAlternatives existing incoming
        size bucket key = Seq.length (IntMap.findWithDefault Seq.empty key bucket)
        added = IntMap.foldlWithKey' (\n key _ -> n + size combined key - size existing key) 0 incoming
    added `seq` pure (if added == 0 then current else Map.insert owner combined current, added)

evictOriginalProjectionMatching :: OriginalProjectionCache -> (Module -> Bool) -> IO ()
evictOriginalProjectionMatching (OriginalProjectionCache _ entries) stale =
  modifyMVar_ entries (pure . Map.filterWithKey (\owner _ -> not (stale owner)))

-- The verified resolver rebind changes neither the STG nor its top spellings.
-- Keep just their names, symbols and positions. No Id, binding, resolver,
-- eligibility decision or projection result lives in this index.
data OriginalStructure = OriginalStructure
  { structureNames :: !(Set Name)
  , structureSymbols :: !(Set SymbolIdentity)
  , structureTops :: !(Set SymbolIdentity)
  , structureIndex :: !ModuleTops
  , structureOrdinals :: !(Map SymbolIdentity [Word32])
  }

originalStructure :: PreparedModule -> OriginalStructure
originalStructure prepared =
  forceHomeNames identities `seq` Set.foldl' (\() -> forceSymbol) () symbols `seq`
    Map.foldl' (\() -> foldl' (\() n -> n `seq` ()) ()) () ordinals `seq`
    OriginalStructure names symbols tops index ordinals
  where
    facts = extractPreparedFacts (pmModule prepared) (map fst (pmBindings prepared))
    identifiers = preparedReferencedIds facts ++ concatMap snd (preparedClosureCaptures facts)
      ++ [binder | (binding,_) <- pmBindings prepared, binder <- topBinders binding]
    home = prepareHomeIndex [prepared]
    identities = indexedHomeNames home
    names = Set.fromList (map varName identifiers)
    symbols = Set.fromList (Map.elems identities ++ map (idSymbol "value") identifiers)
    tops = Set.fromList (Map.elems identities)
    index = detachModuleTops (homeTopIdentities home) identities
    -- The old Map.fromList over surviving groups picked the last eligible
    -- definition. Try candidates in that order using this request's scope.
    ordinals = Map.fromListWith (++)
      [(symbol,[ordinal]) | (ordinal,(binding,_)) <- preparedBindingsWithOrdinals prepared
        , binder <- topBinders binding, Just symbol <- [lookupVarEnv (homeTopIdentities home) binder]]

normalizeStructure :: OriginalStructure -> ProjectionContext -> ProjectionContext
normalizeStructure structure = normalizeOriginalProjectionContext
  (structureNames structure) (structureSymbols structure) (structureTops structure)

normalizeOriginalProjectionContext :: Set Name -> Set SymbolIdentity -> Set SymbolIdentity
  -> ProjectionContext -> ProjectionContext
normalizeOriginalProjectionContext names symbols tops context = context
  { projectionEntry = SymbolIdentity "" "" "value" "" Nothing
  , projectionRetainedGenerations = Map.restrictKeys (projectionRetainedGenerations context) symbols
  , projectionCurrentOriginals = Map.restrictKeys (projectionCurrentOriginals context) names
  , projectionAuxiliaryRoots = Set.toAscList (Set.fromList (projectionAuxiliaryRoots context)
      `Set.intersection` tops) }

lookupCachedOriginalHomeModuleProducts :: StageNativeInputBasis -> OriginalProjectionCache -> HscEnv
  -> Map ModuleName ModIface -> ProjectionContext -> PreparedModule -> IO (Maybe RawModuleProducts)
lookupCachedOriginalHomeModuleProducts basis cache env interfaces context prepared =
  fmap indexedOriginalRaw <$> lookupCachedOriginalWithTops basis cache env interfaces context prepared

-- Even rejected and executable-only modules own complete top censuses.
-- Product outcomes alone cannot reconstruct the worklist's known definitions.
lookupCachedOriginalWithTops :: StageNativeInputBasis -> OriginalProjectionCache -> HscEnv
  -> Map ModuleName ModIface -> ProjectionContext -> PreparedModule
  -> IO (Maybe IndexedOriginal)
lookupCachedOriginalWithTops basis cache env interfaces context prepared = do
  (result,structure) <- lookupOriginalProjection basis cache env interfaces context prepared
  pure $ case result of
    Just (CompleteProjection raw) -> Just (indexedOriginal prepared raw structure)
    _ -> Nothing

indexedOriginal :: PreparedModule -> RawModuleProducts -> OriginalStructure -> IndexedOriginal
indexedOriginal prepared raw structure =
  IndexedOriginal prepared raw (structureTops structure) (structureIndex structure)

-- A component can only consult its own ordinals. Capture just those
-- reservations in the projection cache, so disjoint stage growth neither
-- retains the input basis nor invalidates another component's evidence.
projectionCoverage :: StageNativeInputBasis -> PreparedModule -> Either NativeInventoryError HomeProjection
projectionCoverage basis prepared = do
  scope <- homeModuleProjectionScope basis (pmModule prepared)
  let !coverage = case homeProjectionMode scope of
        ExtendHome held | Just _ <- pmHomeUnit prepared ->
          let ordinals = Set.fromList (map fst (preparedBindingsWithOrdinals prepared))
          in ExtendHome (Map.restrictKeys held ordinals)
        mode -> mode
  pure coverage

lookupOriginalProjection :: StageNativeInputBasis -> OriginalProjectionCache -> HscEnv
  -> Map ModuleName ModIface -> ProjectionContext -> PreparedModule
  -> IO (Maybe OriginalProjectionResult, OriginalStructure)
lookupOriginalProjection basis (OriginalProjectionCache _ entries) env interfaces targetContext prepared = do
  identity <- evaluate prepared >>= makeStableName
  let owner = pmModule prepared
      homes = hsc_all_home_unit_ids env
      hasInterface = maybe False ((== owner) . mi_module) (Map.lookup (moduleName owner) interfaces)
      context = targetContext {projectionCurrentOriginals = basisOriginalBindings basis}
  known <- Map.findWithDefault IntMap.empty owner <$> readMVar entries
  let candidates = projectionCandidates identity known
      donor = listToMaybe candidates
      structure = maybe (originalStructure prepared) (snd . entryStructure) donor
      normalized = normalizeStructure structure context
      eligibility = projectionCoverage basis prepared
      hit = listToMaybe
        [result | OriginalProjectionEntry _ _ oldContext oldHomes oldInterface oldEligibility result <- candidates
          , homes == oldHomes, hasInterface == oldInterface
          , eligibility == oldEligibility, normalized == oldContext]
  enabled <- readTimingEnabled
  when enabled $ do
    emitCount enabled (if isNothing donor then "original_structure_misses" else "original_structure_hits") 1
    when (maybe False isReboundOffer donor) $
      emitCount enabled "original_rebound_structure_hits" 1
  pure (hit,structure)

projectCachedOriginalHomeModuleProducts :: StageNativeInputBasis -> OriginalProjectionCache -> HscEnv
  -> Map ModuleName ModIface -> ProjectionContext -> PreparedModule -> IO (Bool,RawModuleProducts)
projectCachedOriginalHomeModuleProducts basis cache env interfaces context prepared = do
  (hit,result) <- projectCachedOriginalWithTops basis cache env interfaces context prepared
  pure (hit,indexedOriginalRaw result)

projectCachedOriginalWithTops :: StageNativeInputBasis -> OriginalProjectionCache -> HscEnv
  -> Map ModuleName ModIface -> ProjectionContext -> PreparedModule
  -> IO (Bool,IndexedOriginal)
projectCachedOriginalWithTops basis cache@(OriginalProjectionCache _ entries) env interfaces targetContext prepared = do
  (hit,structure) <- lookupOriginalProjection basis cache env interfaces targetContext prepared
  case hit of
    Just (CompleteProjection raw) -> pure (True,indexedOriginal prepared raw structure)
    Just (SiblingProjection groups) -> project structure groups
    Just (SupportProjection groups) -> project structure groups
    Nothing -> project structure Map.empty
 where
  project structure reusable = do
    identity <- evaluate prepared >>= makeStableName
    let owner = pmModule prepared
        homes = hsc_all_home_unit_ids env
        hasInterface = maybe False ((== owner) . mi_module) (Map.lookup (moduleName owner) interfaces)
        normalized = normalizeStructure structure (targetContext {projectionCurrentOriginals = basisOriginalBindings basis})
    enabled <- readTimingEnabled
    observation <- newProjectionObservation enabled
    let RawModuleProducts semantics _ = projectOriginalHomeModuleInputs basis env interfaces normalized prepared structure
          (WholeModuleProjection reusable)
    raw <- forceRawModuleProducts (RawModuleProducts semantics observation)
    when (enabled && not (Map.null reusable)) $ case semantics of
      OriginalModuleSemantics _ _ groups ->
        emitCount enabled "original_rebound_group_hits" (fromIntegral (length
          [() | (ordinal,_,Right _) <- groups, Map.member ordinal reusable]))
      _ -> pure ()
    -- A whole-owner refusal must not replace a valid selection for this unit.
    when (isNothing (pmHomeUnit prepared)) $
      modifyMVar_ entries (evaluate . Map.insertWith mergeOriginalProjectionAlternatives owner
        (singletonOriginalProjection (OriginalProjectionEntry identity structure normalized homes hasInterface
          (projectionCoverage basis prepared) (CompleteProjection raw))))
    pure (False,indexedOriginal prepared raw structure)

originalProjectionBasis :: StageNativeInputBasis -> ProjectionContext -> PreparedModule
  -> (OriginalStructure, ProjectionContext)
originalProjectionBasis basis suppliedContext prepared =
  let structure = originalStructure prepared
  in (structure, normalizeStructure structure (suppliedContext {projectionCurrentOriginals = basisOriginalBindings basis}))

projectRawOriginalHomeModuleProducts :: StageNativeInputBasis -> HscEnv -> Map ModuleName ModIface
  -> ProjectionContext -> PreparedModule -> RawModuleProducts
projectRawOriginalHomeModuleProducts basis env interfaces suppliedContext prepared =
  let (inputs,context) = originalProjectionBasis basis suppliedContext prepared
  in projectOriginalHomeModuleInputs basis env interfaces context prepared inputs (WholeModuleProjection Map.empty)

-- Only whole projections can satisfy complete-module requests. A demand
-- roster indexes the same original ordinals but leaves each result suspended.
data OriginalProjectionRequest result where
  WholeModuleProjection :: ReboundGroups -> OriginalProjectionRequest RawModuleProducts
  SupportRoster :: OriginalProjectionRequest (Maybe (LazyIntMap.IntMap (Maybe SupportGroup)))
  SelectedHomeGroups :: Set Word32 -> OriginalProjectionRequest (Either ProjectionError [ProjectedGroupEvidence])

projectSelectedOriginalHomeGroups :: StageNativeInputBasis -> HscEnv -> Map ModuleName ModIface
  -> ProjectionContext -> PreparedModule -> Set Word32 -> Either ProjectionError [ProjectedGroupEvidence]
projectSelectedOriginalHomeGroups basis env interfaces suppliedContext prepared ordinals =
  let (inputs,context) = originalProjectionBasis basis suppliedContext prepared
  in projectOriginalHomeModuleInputs basis env interfaces context prepared inputs (SelectedHomeGroups ordinals)

projectOriginalHomeModuleInputs :: StageNativeInputBasis -> HscEnv -> Map ModuleName ModIface
  -> ProjectionContext -> PreparedModule -> OriginalStructure -> OriginalProjectionRequest result -> result
projectOriginalHomeModuleInputs basis env interfaces context prepared inputs request = case request of
  WholeModuleProjection reusable -> RawModuleProducts (case requireWholeOwner prepared >> original of
    Left reason -> RejectedOriginalModule owner reason
    Right (Just (OriginalHomeProduct scope _)) | ExtendHome{} <- homeProjectionMode scope ->
      RejectedOriginalModule owner (NativeInventoryProjectionError (ImportedModuleCannotEmitHome owner))
    Right (Just purpose) -> OriginalModuleSemantics WholeOriginal owner (lower purpose reusable Nothing)
    Right Nothing -> ExecutableModuleSemantics owner executable) Nothing
  SupportRoster -> case original of
    Right (Just purpose) -> Just (projectGroups IndependentGroups purpose context Map.empty
      identities id prepared Nothing)
    _ -> Nothing
  SelectedHomeGroups ordinals -> do
    purpose <- original >>= maybe (Left (InvalidPreparedRepresentation
      "selected HOME groups require an original roster and a matching home interface")) Right
    groups <- traverse (\(_,_,result) -> result)
      (lower purpose Map.empty (Just ordinals))
    unless (map (projectedOriginalOrdinal . projectedGroupWire) groups == Set.toAscList ordinals) $
      Left (InvalidPreparedRepresentation "selected HOME ordinal is absent or imported")
    pure groups
  where
    ModuleTops identities _ _ _ = structureIndex inputs
    owner = pmModule prepared
    isHome modul = toUnitId (moduleUnit modul) `Set.member` hsc_all_home_unit_ids env
    original = do
      let originalInterface = case pmCoverage prepared of
            ExactBodySubset -> Nothing
            CompleteSourceModule -> declared
            HomeComponent{} -> declared
          declared = Map.lookup (moduleName owner) interfaces
      purpose <- case originalInterface of
        Just interface | isHome owner && mi_module interface == owner -> do
            scope <- either (Left . NativeInventoryProjectionError) Right (homeModuleProjectionScope basis owner)
            pure (Just (OriginalHomeProduct scope isHome))
        _ -> pure Nothing
      -- Settlement can later receive a matching interface even for a row
      -- projected without one. Neither path can assign ordinals to a view.
      unless (pmHasOriginalRoster prepared) $
        Left (InvalidPreparedRepresentation "HOME ordinals require the original binding roster")
      pure purpose
    executable = traverse (\(_,_,result) -> result) (lower ExecutableTarget Map.empty Nothing)
    lower purpose inherited = projectPreparedModuleGroupResultsWithIdentities purpose context inherited
      identities id prepared

-- Force the local lowering on its executor worker, before incorporation.
-- Failed groups remain values; only infrastructure exceptions abort the batch.
forceRawModuleProducts :: RawModuleProducts -> IO RawModuleProducts
forceRawModuleProducts raw = do
  enabled <- readTimingEnabled
  let timed :: String -> Module -> IO a -> IO a
      timed phase modul action =
        timeModuleDetailPhase enabled "raw_projection_task_service" phase modul action
        -- These are forcing boundaries, not exclusive pure-function costs.
        -- Projection remaining lazy after result WHNF is charged to encoding.
      owner = rawOriginalProductOwner raw
  selected <- timed "raw_result_readiness" owner $ case raw of
    RawModuleProducts (OriginalModuleSemantics _ _ outcomes) _ -> do
      if enabled then do
        _ <- evaluate (length [() | (_,_,result) <- outcomes,
          either (const True) (const True) result])
        pure ()
      else pure ()
      -- preparedBindingGroups issues ascending original ordinals. Force
      -- successful payloads in that order, before retaining compiler identities.
      pure [group | (_,_,Right group) <- outcomes]
    RawModuleProducts (RejectedOriginalModule _ reason) _ -> evaluate reason >> pure []
    RawModuleProducts (ExecutableModuleSemantics _ executable) _ -> do
      outcome <- evaluate executable
      case outcome of
        Left _ -> pure []
        Right groups -> pure groups
  timed "raw_demands_and_encoding" owner $ case rawOriginalProductGroups raw of
    Just _ -> do
      _ <- evaluate (Set.size (rawOriginalProductDemands raw)
        + Set.size (rawOriginalProductBinders raw)
        + sum (map (BS.length . projectedGroupEncodingBytes . projectedGroupEncoding) selected))
      pure ()
    Nothing -> pure ()
  -- Consume the census spine and exact compiler identities on the worker,
  -- releasing the lazy traversal of the completed projection state. DataCons
  -- themselves remain paired with their original compiler environment lifetime.
  timed "raw_retained_identity_forcing" owner $ forM_ selected $ \group -> do
    forM_ (projectedGroupConstructors group) $ \issued -> do
      let con = issuedDataCon issued
          identity = constructorSymbol (issuedConstructorIdentity issued)
      _ <- evaluate (issuedConstructorHostId issued)
      _ <- evaluate (dataConTag con)
      _ <- evaluate (Text.length (symbolUnit identity) + Text.length (symbolModule identity)
        + Text.length (symbolNamespace identity) + Text.length (symbolOccurrence identity)
        + maybe 0 Text.length (symbolRecordParent identity))
      pure ()
    forM_ (projectedGroupYieldSites group) $ \site -> do
      _ <- evaluate (Effect.ysSite site)
      _ <- evaluate (Effect.ysOrdinal site)
      _ <- evaluate (Text.length (Effect.ysOrigin site)
        + siteTypeSize (Effect.ysAnswer site)
        + sum (map siteTypeSize (Effect.ysInputs site))
        + length (Effect.ysInputTypeWitnesses site)
        + maybe 0 Text.length (Effect.ysReplyDeclaration site))
      pure ()
  -- These successful constructor families have already demanded their exact
  -- resolver rows. Wired-in-only resolvers remain unobserved; the census never
  -- forces the module's otherwise dormant resolver just to count its entries.
  resolverCensusEnabled <- if enabled then (== Just "1") <$> lookupEnv "TIDEPOOL_RESOLVER_CENSUS"
    else pure False
  when resolverCensusEnabled $ timed "raw_resolver_census" owner $ do
    census <- censusIssuedResolvers (concatMap projectedGroupConstructors selected)
    emitModuleCounts True "raw_projection_resolver_census" owner
      [ ("constructor_resolver_references", toInteger (resolverReferences census))
      , ("unobserved_resolver_references", toInteger (resolverUnobservedReferences census))
      , ("observed_resolver_indices", toInteger (resolverObservedIndices census))
      , ("indexed_resolver_owners", toInteger (resolverIndexedOwners census))
      , ("demanded_owner_rows", toInteger (resolverDemandedOwnerRows census))
      , ("demanded_interface_alternatives", toInteger (resolverDemandedAlternatives census))
      , ("distinct_demanded_physical_interfaces", toInteger (resolverDistinctDemandedInterfaces census))
      ]
  -- Original encodings are already forced above. Do not serialize the
  -- executable fallback merely to measure it, or count omitted groups as output.
  if enabled then timed "raw_output_census" owner $ do
    let bodies = map (projectedBody . projectedGroupWire) selected
        total f = toInteger (sum (map f bodies))
        (replyBuilds, replyReuses) = replyWorkCounts selected
        counts =
          [ ("successful_groups", toInteger (length selected))
          , ("signatures", total (length . projectedSignatures))
          , ("binding_groups", total (length . projectedBindings))
          , ("sites", total (length . projectedSites))
          , ("constructor_replies", total (length . projectedConstructorReplies))
          , ("reply_graph_builds", toInteger replyBuilds)
          , ("reply_graph_reuses", toInteger replyReuses)
          , ("constructors", total (length . projectedConstructors))
          , ("globals", total (length . projectedGlobals))
          , ("operations", total (length . projectedOperations))
          , ("type_nodes", total (IntMap.size . typeGraphNodes . projectedTypes))
          , ("type_edges", total (sum . map length . IntMap.elems . typeGraphEdges . projectedTypes))
          , ("original_encoding_bytes", case rawOriginalProductGroups raw of
              Nothing -> 0
              Just _ -> toInteger (sum (map
                (BS.length . projectedGroupEncodingBytes . projectedGroupEncoding) selected)))
          ] ++ case rawOriginalProductGroups raw of
            Nothing -> []
            Just outcomes -> [("original_groups", toInteger (length outcomes)),
              ("refused_groups", toInteger (length [() | (_,_,Left _) <- outcomes]))]
    -- Force all aggregate arithmetic within this span, before writing the line.
    _ <- evaluate (sum (map snd counts))
    emitModuleCounts True "raw_projection_output" owner counts
  else pure ()
  observeRawOriginalGroupWork enabled Nothing RawProjectionCompleted raw
  observeRawOriginalGroupWork enabled Nothing RawEncodingDemanded raw
  pure raw
 where
  siteTypeSize siteType = Text.length (Effect.stType siteType)
    + sum (map Text.length (Effect.stModules siteType))
    + sum [Text.length unit + Text.length owner + Text.length occurrence
          | Effect.NominalHead unit owner occurrence <- Effect.stHeads siteType]

rawOriginalProductBinders :: RawModuleProducts -> Set SymbolIdentity
rawOriginalProductBinders raw = Set.fromList
  [symbol | outcomes <- maybe [] pure (rawOriginalProductGroups raw)
    , (_, symbols, _) <- outcomes, symbol <- symbols]

-- Follow the lowered globals, including helpers introduced by projection.
-- A retained generation is already a terminal in the issuing environment.
groupDemands :: ProjectedGroupEvidence -> Set SymbolIdentity
groupDemands evidence = Set.fromList
  [globalIdentity global | global <- projectedGlobals (projectedBody (projectedGroupWire evidence))
    , globalRequiredGeneration global == Nothing]

rawOriginalProductDemands :: RawModuleProducts -> Set SymbolIdentity
rawOriginalProductDemands raw = Set.unions
  [groupDemands evidence | outcomes <- maybe [] pure (rawOriginalProductGroups raw)
    , (_, _, Right evidence) <- outcomes]

-- A selection is local to the worklist. Only forced evidence crosses into
-- the existing projection cache, never the lazy roster or its environment.
type SupportGroup = (Word32, [SymbolIdentity], Either ProjectionError ProjectedGroupEvidence)
data SupportSelection = SupportSelection
  !(Set SymbolIdentity)
  (SymbolIdentity -> Maybe SupportGroup)
  !(Map Word32 SupportGroup)
  (Map Word32 SupportGroup -> IO (Bool, IndexedOriginal))

-- Includes private and floated tops known only after lowering. The complete
-- unit census routes demand; it grants neither reach nor emitted coverage.
supportSymbols :: SupportSelection -> Set SymbolIdentity
supportSymbols (SupportSelection symbols _ _ _) = symbols

beginSupportSelection :: StageNativeInputBasis -> OriginalProjectionCache -> HscEnv
  -> Map ModuleName ModIface -> ProjectionContext -> PreparedModule -> IO (Maybe SupportSelection)
beginSupportSelection basis cache@(OriginalProjectionCache _ entries) env interfaces context prepared = do
  (previous,structure) <- lookupOriginalProjection basis cache env interfaces context prepared
  let normalized = normalizeStructure structure (context {projectionCurrentOriginals = basisOriginalBindings basis})
      owner = pmModule prepared
      homes = hsc_all_home_unit_ids env
      resolve lookupGroup binder = listToMaybe
        [group | ordinal <- Map.findWithDefault [] binder (structureOrdinals structure)
               , Just group <- [lookupGroup ordinal]]
      (saved,rebound) = case previous of
        Just (SupportProjection groups) -> (groups,False)
        Just (SiblingProjection groups) -> (groups,True)
        _ -> (Map.empty,False)
      reuse ordinal = do
        (binders,evidence) <- Map.lookup ordinal saved
        pure (ordinal,binders,Right evidence)
      publish groups = do
        let added = Map.difference groups saved
            hit = Map.null added
            raw values token = RawModuleProducts (OriginalModuleSemantics SelectedOriginal owner (Map.elems values)) token
        enabled <- readTimingEnabled
        emitCount enabled "original_support_new_groups" (fromIntegral (Map.size added))
        when rebound $ do
          emitCount enabled "original_rebound_group_offers" (fromIntegral (Map.size saved))
          emitCount enabled "original_rebound_group_hits" (fromIntegral (Map.size groups - Map.size added))
        observation <- if hit then pure Nothing else newProjectionObservation enabled
        -- Only reached sibling results become receiver-issued alternatives.
        when (rebound || not hit) $ do
          _ <- forceRawModuleProducts (raw added observation)
          identity <- evaluate prepared >>= makeStableName
          -- Preserve earlier local demand. A sibling's wider offer is private
          -- to this attempt until the receiver actually reaches each group.
          let retained = if rebound then Map.intersection saved groups else saved
              !available = Map.union retained (Map.fromList
                [(ordinal,(binders,evidence)) | (ordinal,binders,Right evidence) <- Map.elems added])
          modifyMVar_ entries (evaluate . Map.insertWith mergeOriginalProjectionAlternatives owner
            (singletonOriginalProjection (OriginalProjectionEntry identity structure normalized homes True
              (projectionCoverage basis prepared) (SupportProjection available))))
        let token = if Map.size groups == Map.size added then observation else Nothing
        pure (hit,indexedOriginal prepared (raw groups token) structure)
  case previous of
    Just (CompleteProjection raw) -> pure $ do
      groups <- rawOriginalProductGroups raw
      let complete = Map.fromDistinctAscList [(ordinal,group) | group@(ordinal,_,_) <- groups]
          -- A raw diagnostic token names the entire observed outcome set.
          -- Selecting fewer groups does not re-emit that observation.
          select reached =
            let token | Map.size reached == Map.size complete = rawProjectionObservation raw
                      | otherwise = Nothing
            in pure (True,indexedOriginal prepared
              (RawModuleProducts (OriginalModuleSemantics SelectedOriginal owner (Map.elems reached)) token) structure)
      pure (SupportSelection (structureTops structure) (resolve (`Map.lookup` complete)) Map.empty select)
    _ -> pure $ do
      groups <- projectOriginalHomeModuleInputs basis env interfaces normalized prepared structure SupportRoster
      let fresh ordinal = LazyIntMap.lookup (fromIntegral ordinal) groups >>= id
          lookupGroup binder = case resolve reuse binder of
            Just group -> Just group
            Nothing -> resolve fresh binder
      pure (SupportSelection (structureTops structure) lookupGroup Map.empty publish)

extendSupportSelection :: Set SymbolIdentity -> SupportSelection -> (SupportSelection, Set SymbolIdentity)
extendSupportSelection requested (SupportSelection symbols resolve reached finish) =
  let added = Map.fromList [(ordinal,group) | symbol <- Set.toList requested
        , Just group@(ordinal,_,_) <- [resolve symbol], Map.notMember ordinal reached]
  in (SupportSelection symbols resolve (Map.union reached added) finish,
       Set.unions [groupDemands evidence | (_,_,Right evidence) <- Map.elems added])

finishSupportSelection :: SupportSelection -> IO (Bool,IndexedOriginal)
finishSupportSelection (SupportSelection _ _ reached finish) = finish reached

-- Each issued component keeps its own evidence arena and projection cache
-- entry. Settlement and certification see one selection per defining owner,
-- in the coordinates assigned before any reachability filter.
assembleOriginalProducts :: [IndexedOriginal] -> Either ProjectionError [RawModuleProducts]
assembleOriginalProducts rows = traverse assemble $ Map.toAscList $
  Map.fromListWith (<>) [(pmModule (indexedOriginalModule row),row NE.:| []) | row <- rows]
  where
    assemble (_,row NE.:| []) | isNothing (pmHomeUnit (indexedOriginalModule row)) =
      pure (indexedOriginalRaw row)
    assemble (owner,units) = do
      unless (validateHomeUnits (indexedOriginalModule <$> units)) $
        Left (InvalidPreparedRepresentation "incompatible or overlapping HOME components")
      let symbols = map indexedOriginalSymbols (NE.toList units)
      unless (Set.size (Set.unions symbols) == sum (map Set.size symbols)) $
        Left (InvalidPreparedIdentity "ambiguous HOME component binder")
      fragments <- traverse (selected owner . indexedOriginalRaw) units
      let outcomes = concat (NE.toList fragments)
          ordered = Map.fromList [(ordinal,group) | group@(ordinal,_,_) <- outcomes]
      unless (Map.size ordered == length outcomes) $
        Left (InvalidPreparedIdentity "overlapping HOME component group coordinates")
      case units of
        row NE.:| [] -> pure (indexedOriginalRaw row)
        _ -> pure (RawModuleProducts (OriginalModuleSemantics SelectedOriginal owner (Map.elems ordered)) Nothing)
    selected owner (RawModuleProducts (OriginalModuleSemantics SelectedOriginal issued groups) _)
      | issued == owner = Right groups
    selected _ _ = Left (InvalidPreparedRepresentation "HOME component lacks a selected projection")

-- Settlement runs only after queued/running work and completion-driven demand
-- are empty. Native cycles are ordinary identity edges, never scheduling gates.
settleOriginalHomeModuleProducts :: HscEnv -> Set SymbolIdentity
  -> [RawModuleProducts] -> (PreparedModuleProducts, Set SymbolIdentity)
settleOriginalHomeModuleProducts env externalBinders =
  settleOriginalHomeModuleProductsWithoutOwners env externalBinders Set.empty

-- Canonical admission may withdraw an owner with no captured native Core.
-- Every consumer of a sibling binder sees the same atomic owner refusal.
settleOriginalHomeModuleProductsWithoutOwners :: HscEnv -> Set SymbolIdentity
  -> Set Module -> [RawModuleProducts] -> (PreparedModuleProducts, Set SymbolIdentity)
settleOriginalHomeModuleProductsWithoutOwners env externalBinders withdrawn rows =
  let isHome owner = toUnitId (moduleUnit owner) `Set.member` hsc_all_home_unit_ids env
      originalRows = [(rawOriginalProductOwner raw, outcomes)
        | raw <- rows, rawOriginalProductOwner raw `Set.notMember` withdrawn
        , Just outcomes <- [rawOriginalProductGroups raw]]
      groupOwners = Map.fromList
        [(symbol, (owner, ordinal)) | (owner, outcomes) <- originalRows
          , (ordinal, symbols, _) <- outcomes, symbol <- symbols]
      failedBinders = Set.fromList
        [symbol | (_, outcomes) <- originalRows
          , (_, symbols, Left _) <- outcomes, symbol <- symbols]
      dependencies = Map.fromList
        [((owner, projectedOriginalOrdinal projected), Set.fromList
            [globalIdentity global | global <- projectedGlobals (projectedBody projected)
              , globalRequiredGeneration global == Nothing])
          | (owner, outcomes) <- originalRows, (_, _, Right evidence) <- outcomes
          , let projected = projectedGroupWire evidence]
      unavailableHomeReferences = Set.filter
        (\identity -> isHome (symbolOwner identity)
          && identity `Set.notMember` externalBinders && Map.notMember identity groupOwners)
        (Set.unions [rawOriginalProductDemands raw | raw <- rows
          , rawOriginalProductOwner raw `Set.notMember` withdrawn])
      blockedHome = closeUnavailableOriginalGroups dependencies groupOwners unavailableHomeReferences
      blocked
        | Set.null failedBinders = blockedHome
        | otherwise = closeUnavailableOriginalGroups dependencies groupOwners
            (Set.union failedBinders unavailableHomeReferences)
      unavailableOwners
        | Set.null blockedHome = Set.empty
        | otherwise =
            let affected = Set.map fst blockedHome
                seeds = Set.fromList [key | key@(owner,_) <- Map.elems groupOwners, Set.member owner affected]
            in closeUnavailableOriginalModules dependencies groupOwners seeds
      -- Withdrawal can remove available bodies. It cannot turn an invalid
      -- owner into a missing dependency eligible for executable recovery.
      finish (RawModuleProducts (RejectedOriginalModule owner reason) _) = (owner, Left reason, [])
      finish raw | rawOriginalProductOwner raw `Set.member` withdrawn =
        (rawOriginalProductOwner raw, Left (UnavailableOriginalHomeDependencies
          (Set.toAscList (rawOriginalProductBinders raw))), [])
      finish (RawModuleProducts (ExecutableModuleSemantics owner executable) _) =
        (owner, executable, [])
      finish raw@(RawModuleProducts (OriginalModuleSemantics _ _ outcomes) _)
        | rawOriginalProductOwner raw `Set.member` unavailableOwners =
          (rawOriginalProductOwner raw,
            Left (UnavailableOriginalHomeDependencies (Set.toAscList unavailableHomeReferences)), [])
        | otherwise =
          let owner = rawOriginalProductOwner raw
              failed = [OriginalGroupOmission ordinal symbols (ProjectionFailed reason)
                | (ordinal, symbols, Left reason) <- outcomes]
              retained = [projected | (ordinal, _, Right projected) <- outcomes
                , (owner, ordinal) `Set.notMember` blocked]
              unavailableDependencies projected = Set.fromList
                [globalIdentity global | global <- projectedGlobals (projectedBody projected)
                  , globalRequiredGeneration global == Nothing
                  , maybe False (`Set.member` blocked)
                      (Map.lookup (globalIdentity global) groupOwners)]
              dependent = [OriginalGroupOmission ordinal (projectedBinders projected)
                    (DependsOnUnavailable (Set.toAscList (unavailableDependencies projected)))
                | (ordinal, _, Right evidence) <- outcomes, (owner, ordinal) `Set.member` blocked
                , let projected = projectedGroupWire evidence]
          in (owner, Right retained, failed ++ dependent)
      withOrigin raw =
        let (owner,outcome,omissions) = finish raw
            origin = case rawOriginalProductGroups raw of
              Just _ -> Just raw
              Nothing -> Nothing
        in (owner,outcome,omissions,origin)
  in (PreparedModuleProducts (map withOrigin rows), unavailableHomeReferences)

symbolOwner :: SymbolIdentity -> Module
symbolOwner identity = mkModule
  (stringToUnit (Text.unpack (symbolUnit identity)))
  (mkModuleName (Text.unpack (symbolModule identity)))

preparedModuleProductOutcomes :: PreparedModuleProducts
  -> [(Module, Either ProjectionError [ProjectedGroup])]
preparedModuleProductOutcomes (PreparedModuleProducts outcomes) =
  [(owner, map projectedGroupWire <$> outcome) | (owner, outcome, _, _) <- outcomes]

-- Compiler diagnostics can distinguish reply graph construction from replay
-- without inferring it from the number of published reply rows.
preparedModuleProductReplyWork :: PreparedModuleProducts
  -> [(Module, Either ProjectionError (Int, Int))]
preparedModuleProductReplyWork (PreparedModuleProducts outcomes) =
  [(owner, replyWorkCounts <$> outcome) | (owner, outcome, _, _) <- outcomes]

-- The exact encoding plan follows its semantic group through settlement. No
-- caller reconstructs the pairing from owner names or original ordinals.
preparedModuleProductEncodings :: PreparedModuleProducts
  -> [(Module, Either ProjectionError [ProjectedGroupEncoding])]
preparedModuleProductEncodings products =
  [(owner, maybe [] settledEncodings <$> outcome) | (owner,outcome) <- settledModuleProductRows products]

-- Constructed exclusively from the settlement that selected these groups.
data SettledModuleGroups = SettledModuleGroups Module (Maybe RawModuleProducts) (NE.NonEmpty ProjectedGroupEvidence)

settledEncodings :: SettledModuleGroups -> [ProjectedGroupEncoding]
settledEncodings (SettledModuleGroups _ _ groups) = map projectedGroupEncoding (NE.toList groups)

settledModuleProductRows :: PreparedModuleProducts -> [(Module, Either ProjectionError (Maybe SettledModuleGroups))]
settledModuleProductRows (PreparedModuleProducts outcomes) =
  [(owner, select owner origin <$> outcome) | (owner,outcome,_,origin) <- outcomes]
  where
    select owner origin = fmap (SettledModuleGroups owner origin) . NE.nonEmpty

encodeSettledModuleProduct :: Maybe OriginalProjectionCache -> SettledModuleGroups -> ArtifactBytes
  -> IO (Bool, ModuleProductEncoding, IO ())
encodeSettledModuleProduct cache (SettledModuleGroups owner origin evidence) interface =
  case origin of
    Just (RawModuleProducts (OriginalModuleSemantics SelectedOriginal _ _) _) ->
      issue (SelectedModuleGroups encoded)
    Just _ -> issue complete
    Nothing -> freshRow complete
  where
    unit = Text.pack (unitString (moduleUnit owner))
    name = Text.pack (moduleNameString (moduleName owner))
    key = (unit,name)
    bytes = artifactBytes interface
    encoded = fmap projectedGroupEncoding evidence
    complete = CompleteModuleGroups (NE.toList encoded)
    freshRow groups = pure (False,prepareModuleProductEncodingFromGroups unit name bytes groups,pure ())
    issue groups = case cache >>= originalProjectionRowOwner of
      Nothing -> freshRow groups
      Just inputs -> do
        previous <- lookupModuleRowDonor inputs key
        case previous >>= (\donor -> reuseModuleProductDonor donor unit name bytes groups) of
          Just encoding -> pure (True,encoding,pure ())
          Nothing -> do
            let (fresh,charge,materialize) = retainModuleProductDonor unit name bytes groups
                publish = do
                  (_,_,available) <- moduleRowRetention inputs
                  when (charge <= available) $ materialize >>= publishModuleRowDonor inputs
            pure (False,fresh,publish)

preparedModuleProductOmissions :: PreparedModuleProducts
  -> [(Module, [OriginalGroupOmission])]
preparedModuleProductOmissions (PreparedModuleProducts outcomes) =
  [(owner, omissions) | (owner, _, omissions, _) <- outcomes]

-- A missing target can be an alias of a rejected group. Follow only the
-- edges settlement actually withdrew, never other failures in the module.
-- Build the index on the failure path, outside successful publication.
omittedSiteRejection :: PreparedModuleProducts -> SymbolIdentity -> Maybe ProjectionError
omittedSiteRejection products root = search Set.empty [root]
  where
    reasons = Map.fromList
      [(binder, omittedOriginalReason omission)
      | (_, omissions) <- preparedModuleProductOmissions products
      , omission <- omissions, binder <- omittedOriginalBinders omission]
    search _ [] = Nothing
    search seen (binder:rest)
      | Set.member binder seen = search seen rest
      | otherwise = case Map.lookup binder reasons of
          Just (ProjectionFailed refusal@RejectedTypedSite{}) -> Just refusal
          Just (DependsOnUnavailable dependencies) -> next (dependencies ++ rest)
          _ -> next rest
      where next = search (Set.insert binder seen)

-- | Successful published groups retain the compiler constructors from their
-- own lowering. Mismatched compiler evidence is an admission failure, including
-- on a warm original-projection hit. Unavailable groups contribute no metadata.
preparedModuleProductConstructors :: PreparedModuleProducts -> Either ProjectionError [IssuedConstructor]
preparedModuleProductConstructors (PreparedModuleProducts outcomes) = do
  selected <- fmap concat $ forM outcomes $ \(_,outcome,_,_) -> case outcome of
    Left _ -> pure []
    Right groups -> fmap concat $ forM groups $ \evidence -> do
      let group = projectedGroupWire evidence
          cons = projectedGroupConstructors evidence
          declarations = projectedConstructors (projectedBody group)
      unless (length declarations == length cons && and (zipWith agrees declarations cons)) $
        Left (InvalidPreparedIdentity "published original constructor differs from its compiler provenance")
      pure cons
  _ <- foldM admit Map.empty selected
  pure selected
 where
  agrees declaration issued = constructorIdentity declaration == issuedConstructorIdentity issued
    && constructorHostId declaration == issuedConstructorHostId issued
    && constructorTag declaration == fromIntegral (dataConTag (issuedDataCon issued))
  admit known issued =
    let hostId = issuedConstructorHostId issued
        identity = issuedConstructorIdentity issued
    in case Map.lookup hostId known of
      Just previous | previous /= identity ->
        Left (InvalidPreparedIdentity "distinct original constructor identities share one runtime host id")
      Just _ -> Right known
      Nothing -> Right (Map.insert hostId identity known)

-- | Native site metadata and the wire site/type graph come from the same
-- selected tops. Withdrawing a group withdraws both, including on cache hits.
preparedModuleProductYieldSites :: PreparedModuleProducts -> Either ProjectionError [Effect.YieldSite]
preparedModuleProductYieldSites (PreparedModuleProducts outcomes) = do
  selected <- fmap concat $ forM outcomes $ \(_,outcome,_,_) -> case outcome of
    Left _ -> pure []
    Right groups -> fmap concat $ forM groups $ \evidence -> do
      let rows = projectedSites (projectedBody (projectedGroupWire evidence))
          sites = projectedGroupYieldSites evidence
          agrees row site = siteId row == Effect.ysSite site
            && siteOrigin row == Effect.ysOrigin site
            && siteOrdinal row == Effect.ysOrdinal site
            && length (siteInputs row) == length (Effect.ysInputs site)
      unless (length rows == length sites && and (zipWith agrees rows sites)) $
        Left (InvalidPreparedIdentity "published original site differs from its compiler provenance")
      pure sites
  either (Left . InvalidPreparedIdentity . ("conflicting original site metadata: " <>) . Text.pack . show)
    Right (Effect.mergeYieldSites selected)

-- Validate all settled groups together. Only the very selections used to
-- encode admitted module rows contribute metadata to publication.
preparedModuleProductGroupMetadata :: PreparedModuleProducts -> [SettledModuleGroups]
  -> Either ProjectionError [(PriorHomeGroup, ([IssuedConstructor], [Effect.YieldSite]))]
preparedModuleProductGroupMetadata products selected = do
  _ <- preparedModuleProductConstructors products
  _ <- preparedModuleProductYieldSites products
  pure
    [ ((unit, name, Nothing, fromIntegral (projectedOriginalOrdinal (projectedGroupWire evidence))),
        (projectedGroupConstructors evidence, projectedGroupYieldSites evidence))
    | SettledModuleGroups owner _ groups <- selected
    , let unit = Text.pack (unitString (moduleUnit owner))
          name = Text.pack (moduleNameString (moduleName owner))
    , evidence <- NE.toList groups ]

-- | Find every projected original group that transitively imports an
-- unavailable original binder. Dependency edges are identities emitted by
-- actual 'GlobalDecl's; retained-generation imports are removed by the caller.
closeUnavailableOriginalGroups
  :: Ord key => Map key (Set SymbolIdentity) -> Map SymbolIdentity key
  -> Set SymbolIdentity -> Set key
closeUnavailableOriginalGroups dependencies owners unavailable
  | Set.null unavailable = Set.empty
  | otherwise = closeOriginalDependants id dependencies owners initial
  where
    initial = Set.union
      (Set.fromList (mapMaybe (`Map.lookup` owners) (Set.toList unavailable)))
      (Set.fromList
        [group | (group, symbols) <- Map.toList dependencies
        , not (Set.disjoint symbols unavailable)])

-- A module-level product is atomic. Once one of its groups makes the module
-- unavailable, consumers of any sibling binder must also miss that owner.
closeUnavailableOriginalModules
  :: Ord owner
  => Map (owner, ordinal) (Set SymbolIdentity)
  -> Map SymbolIdentity (owner, ordinal)
  -> Set (owner, ordinal)
  -> Set owner
closeUnavailableOriginalModules dependencies owners initial =
  closeOriginalDependants fst dependencies owners (Set.map fst initial)

-- Resolve each inter-group edge once at the requested granularity. Projecting
-- both ends to the module makes withdrawal of siblings implicit in the walk.
closeOriginalDependants :: Ord key => (group -> key) -> Map group (Set SymbolIdentity)
  -> Map SymbolIdentity group -> Set key -> Set key
closeOriginalDependants project dependencies owners initial = go (Set.toList initial) initial
  where
    dependants = Map.fromListWith Set.union
      [(project source, Set.singleton (project consumer))
      | (consumer, symbols) <- Map.toList dependencies
      , symbol <- Set.toList symbols
      , Just source <- [Map.lookup symbol owners]]
    go [] blocked = blocked
    go (key : pending) blocked =
      let fresh = Map.findWithDefault Set.empty key dependants `Set.difference` blocked
      in go (Set.toList fresh ++ pending) (blocked `Set.union` fresh)

projectPreparedModuleGroupsSelected :: ProjectionContext -> PreparedModule
  -> Maybe (Set Word32) -> Either ProjectionError [ProjectedGroup]
projectPreparedModuleGroupsSelected = projectPreparedModuleGroupsFor ExecutableTarget

projectPreparedModuleGroupsFor :: ProjectionPurpose -> ProjectionContext -> PreparedModule
  -> Maybe (Set Word32) -> Either ProjectionError [ProjectedGroup]
projectPreparedModuleGroupsFor purpose context prepared selection =
  traverse (\(_, _, result) -> result)
    (projectPreparedModuleGroupOutcomesFor purpose context prepared selection)

projectPreparedModuleGroupOutcomesFor :: ProjectionPurpose -> ProjectionContext -> PreparedModule
  -> Maybe (Set Word32) -> [(Word32, [SymbolIdentity], Either ProjectionError ProjectedGroup)]
projectPreparedModuleGroupOutcomesFor purpose context prepared selection =
  [(ordinal,symbols,projectedGroupWire <$> result)
  | (ordinal,symbols,result) <- projectPreparedModuleGroupResultsFor purpose context prepared selection]

projectPreparedModuleGroupResultsFor :: ProjectionPurpose -> ProjectionContext -> PreparedModule
  -> Maybe (Set Word32) -> [(Word32, [SymbolIdentity], Either ProjectionError ProjectedGroupEvidence)]
projectPreparedModuleGroupResultsFor purpose context prepared selection =
  projectPreparedModuleGroupResultsWithIdentities purpose context Map.empty
    (buildTopIdentityMap [prepared]) id prepared selection

projectPreparedModuleGroupResultsWithIdentities :: ProjectionPurpose -> ProjectionContext -> ReboundGroups
  -> VarEnv SymbolIdentity -> (Word32 -> Word32) -> PreparedModule -> Maybe (Set Word32)
  -> [(Word32, [SymbolIdentity], Either ProjectionError ProjectedGroupEvidence)]
projectPreparedModuleGroupResultsWithIdentities = projectGroups ShareReplyRecipes

data GroupProjection result where
  ShareReplyRecipes :: GroupProjection [SupportGroup]
  IndependentGroups :: GroupProjection (LazyIntMap.IntMap (Maybe SupportGroup))

projectGroups :: GroupProjection result -> ProjectionPurpose -> ProjectionContext -> ReboundGroups
  -> VarEnv SymbolIdentity -> (Word32 -> Word32) -> PreparedModule -> Maybe (Set Word32)
  -> result
projectGroups strategy purpose context inherited identities codeOrdinal prepared selection =
  case strategy of
    ShareReplyRecipes -> snd (mapAccumL projectNext emptyReplyRecipeCache (mapMaybe surviving numbered))
    -- The receiving module owns the views. Only demanded ordinals evaluate
    -- current eligibility and lower evidence, with a fresh recipe cache.
    IndependentGroups -> LazyIntMap.fromDistinctAscList
      [(fromIntegral ordinal, independent row) | row@(ordinal,_) <- numbered]
  where
    numbered = preparedBindingGroups prepared
    independent row = do
      (ordinal,item,onlyGroup) <- surviving row
      pure (ordinal,groupBinderSymbols item,fst <$> projectOne emptyReplyRecipeCache ordinal item onlyGroup)
    -- The receiver's surviving list determines order and demand. A borrowed
    -- group brings its complete arena but never another traversal's recipes.
    projectNext recipes (ordinal, _, _)
      | Just (binders,group) <- Map.lookup ordinal inherited =
          (recipes,(ordinal,binders,Right group))
    projectNext recipes (ordinal, item, onlyGroup) =
      let outcome = projectOne recipes ordinal item onlyGroup
      in case outcome of
        Left failure -> (recipes, (ordinal, groupBinderSymbols item, Left failure))
        Right (group, next) -> (next, (ordinal, groupBinderSymbols item, Right group))
    evidenceIndex = indexPreparedEvidence prepared
    surviving (ordinal,onlyGroup) = case pmBindings onlyGroup of
      [item@(binding,_)]
        | maybe True (Set.member ordinal) selection
        , not (null (topBinders binding))
        , keep ordinal item -> Just (ordinal,item,onlyGroup)
      _ -> Nothing
    keep ordinal item@(binding,_) = case purpose of
      ExecutableTarget -> keepPreparedTop context binding
      OriginalHomeProduct scope _ -> either (const True) id (eligible scope ordinal item)
    eligible scope ordinal item@(binding,_) = homeProjectionKeepsGroup scope ordinal
      [(varName binder, retainedGenerationOf context binder) | binder <- topBinders binding]
      (groupBinderSymbols item)
    groupBinderSymbols (binding, _) =
      mapMaybe (lookupVarEnv identities) (topBinders binding)
    owner = (Text.pack (unitString (moduleUnit (pmModule prepared))),
             Text.pack (moduleNameString (moduleName (pmModule prepared))))
    modulePlan = buildModuleEvidencePlan (initialFor (OriginalGroupScope Set.empty)) prepared
    initialFor scope = PState 0 0 emptyVarEnv emptyVarEnv emptyVarEnv identities
        Map.empty [] Map.empty 0 0 0 0 emptyVarEnv Seq.empty (pmIdentityResolver prepared) Map.empty Seq.empty Seq.empty Map.empty Map.empty Map.empty Seq.empty Seq.empty Map.empty
        (projectionTarget context) (projectionRetainedGenerations context)
        (if pmCoverage prepared == CompleteSourceModule
          then Set.singleton owner else Set.empty)
        (projectionFormattingAuthority context) (projectionTimeAuthority context)
        (projectionJsonAuthority context) (projectionTextUnit context) scope purpose FinalEntryContracts [] []
    projectOne recipes ordinal item@(binding, _) onlyGroup = do
      case purpose of
        ExecutableTarget -> pure ()
        OriginalHomeProduct scope _ -> either (Left . NativeInventoryProjectionError) (const (Right ()))
          (eligible scope ordinal item)
      checkSiteRejections context
        [(prepared, rejection) | rejection <- selectOwnedEvidence (topBinders binding)
          (evidenceRejectionsByOwner evidenceIndex)]
      -- A rejected site deliberately leaves the surface in Core. Report its
      -- actionable cause before checking for otherwise unaccounted intrinsics.
      refuseUnelaboratedIntrinsics [prepared] [onlyGroup]
      binders <- traverse (\binder -> maybe
        (Left (UnsupportedPreparedShape "prepared top has no identity")) Right
        (lookupVarEnv identities binder)) (topBinders binding)
      -- A resolved symbol outside this group belongs to a different group.
      -- Same-owner globals absent from a HOME component's own roster remain
      -- imports. Settlement will require their selected supplier or generation.
      let initial = initialFor (OriginalGroupScope (Set.fromList binders))
      selected <- selectPreparedEvidence evidenceIndex (topBinders binding)
      let evidence = selected { selectedEvidencePlan = Just modulePlan }
      ((groups, types, sites, verbSites, nextRecipes, replyWork, jsonLayout), final) <- runStateT
        (do auxiliary <- validatePreparedEvidence context [onlyGroup] [evidence] []
            preallocate [onlyGroup]
            groups <- projectModule onlyGroup
            (types, sites, verbSites, nextRecipes, replyWork) <-
              lowerPreparedEvidence recipes [onlyGroup] [evidence] auxiliary
            jsonLayout <- lowerJsonLayout [onlyGroup]
            pure (groups, types, sites, verbSites, nextRecipes, replyWork, jsonLayout)) initial
      pure (ProjectedGroupEvidence (prepareProjectedGroupEncoding (ProjectedGroup
        { projectedOriginalOrdinal = codeOrdinal ordinal
        , projectedBinders = binders
        , projectedBody = ProjectedGroupBody
            { projectedEnvelope = ProgramEnvelope schemaVersion
                (projectionProfile context) (projectionToolchain context)
                executionAbiVersion (projectionTarget context)
            , projectedSignatures = toList (signatures final)
            , projectedGlobals = toList (globalDecls final)
            , projectedConstructors = toList (constructorDecls final)
            , projectedOperations = toList (operationDecls final)
            , projectedBindings = map NonRecursive (reverse (implicitTops final)) ++ groups
            , projectedTypes = types
            , projectedSites = sites
            , projectedConstructorReplies = verbSites
            , projectedJsonLayout = jsonLayout
            }
        })) (map fst (toList (constructors final))) (map psSite (selectedEvidenceSites evidence)) replyWork (originalTypeUses final),
        nextRecipes)

-- A package product retains the defining version and the evidence issued by
-- the same final group lowering. It carries no source or installation authority.
data ProjectedPackageGroup = ProjectedPackageGroup
  { packageGroupModule :: Module
  , packageGroupVersion :: BS.ByteString
  , packageGroupInterface :: ArtifactBytes
  , projectedPackageEvidence :: ProjectedGroupEvidence
  }

projectedPackageModule :: ProjectedPackageGroup -> Module
projectedPackageModule = packageGroupModule

projectedPackageDefiningVersion :: ProjectedPackageGroup -> BS.ByteString
projectedPackageDefiningVersion = packageGroupVersion

projectedPackageInterfaceBody :: ProjectedPackageGroup -> ArtifactBytes
projectedPackageInterfaceBody = packageGroupInterface

projectedPackageInterfaceSha256 :: ProjectedPackageGroup -> BS.ByteString
projectedPackageInterfaceSha256 = artifactDigestBytes . projectedPackageInterfaceBody

projectedPackageEncoding :: ProjectedPackageGroup -> ProjectedGroupEncoding
projectedPackageEncoding = projectedGroupEncoding . projectedPackageEvidence

projectedPackageConstructors :: ProjectedPackageGroup -> [IssuedConstructor]
projectedPackageConstructors = projectedGroupConstructors . projectedPackageEvidence

projectedPackageYieldSites :: ProjectedPackageGroup -> [Effect.YieldSite]
projectedPackageYieldSites = projectedGroupYieldSites . projectedPackageEvidence

-- Called on the final recovered closure, after its publication checks. Identity
-- assignment sees every completed unit before reachability selects groups. The
-- canonical preparation's complete-owner spellings keep private names stable
-- when later demand adds a sibling component. Group-local ordinals are not part
-- of package code identity; the exact binders and body identify the product.
projectPreparedPackageGroups :: PreparedBodyCache -> ProjectionContext -> [PreparedComponents]
  -> PreparedReachability -> IO (Either ProjectionError [ProjectedPackageGroup])
projectPreparedPackageGroups cache context components reach =
  runExceptT $ fst <$> projectPreparedPackageGroupsWithIdentities cache context components reach
    (buildTopIdentityMap (concatMap preparedComponentModules components))

projectPreparedPackageGroupsWithIdentities :: PreparedBodyCache -> ProjectionContext -> [PreparedComponents]
  -> PreparedReachability -> VarEnv SymbolIdentity -> ExceptT ProjectionError IO ([ProjectedPackageGroup], Maybe [PackageGroupDonor])
projectPreparedPackageGroupsWithIdentities cache context components reach identities = do
  unless (length owners == Set.size (Set.fromList owners))
    (throwError (InvalidPreparedRepresentation "package projection repeats a defining owner"))
  rows <- concat <$> traverse projectComponent components
  liftIO $ do
    timing <- readTimingEnabled
    when timing $ do
      let reused = [group | (True,group,_) <- rows]
      emitCount True "package_projection.lowered_groups" (fromIntegral (length rows - length reused))
      emitCount True "package_projection.reused_groups" (fromIntegral (length reused))
      emitCount True "package_projection.reused_bytes" (sum
        [fromIntegral (BS.length (projectedGroupEncodingBytes (projectedPackageEncoding group))) | group <- reused])
  -- Detach the same static evidence as a unit hit. The transient lowering
  -- also owns unneeded type-use state for the consuming projection.
  let selected (_,group,Just (PackageGroupDonor _ _ encoding issued)) =
        group {projectedPackageEvidence = ProjectedGroupEvidence encoding issued [] mempty []}
      selected (_,group,Nothing) = group
  pure (map selected rows, traverse (\(_,_,donorRow) -> donorRow) rows)
  where
    -- Shared package definitions cannot borrow the consuming target's answer roots.
    packageContext = context
      { projectionEntry = SymbolIdentity "" "" "value" "" Nothing
      , projectionAuxiliaryRoots = [] }
    owners = map (fatOriginalOwner . preparedComponentVersion) components
    envelope = packageEnvelope context
    authorities = packageProjectionAuthorities context
    -- projectReference checks raw spellings before resolving globals, while
    -- internGlobal consults generations at the assigned spelling. Neither
    -- lookup may acquire a generation or an Original through a cached result.
    matches (PackageSymbolUse name raw mapped) =
      lookupUFM_Directly identities (getUnique name) == mapped
      && Map.notMember name (projectionCurrentOriginals context)
      && Map.notMember raw (projectionRetainedGenerations context)
      && maybe True (\symbol -> Map.notMember symbol (projectionRetainedGenerations context)) mapped
    reuse (PackageGroupDonor prior uses encoding issued)
      | prior == authorities, projectedEnvelope (projectedBody group) == envelope
      , all matches uses =
          Just (projectedBinders group, ProjectedGroupEvidence encoding issued [] mempty [])
      | otherwise = Nothing
      where group = projectedGroupEncodingInput encoding
    -- A single physical unit already retains its exact resolver, carrier and
    -- private spelling view. Never move static replies to a different unit.
    -- JSON layouts can retain HOME constructors, so keep those request-local.
    donor prepared binding evidence
      | not (preparedUsesSiteAuthority prepared)
      , null (pmSiteRejections prepared), null (pmPreparedSites prepared)
      , null (projectedGroupYieldSites evidence), null (projectedSites body)
      , all (staticReply . snd) (projectedConstructorReplies body)
      , isNothing (projectedJsonLayout body)
      , all matches uses =
          BS.length (projectedGroupEncodingBytes encoding) `seq`
            foldr seq () issued `seq` Just (PackageGroupDonor authorities uses encoding issued)
      | otherwise = Nothing
      where
        encoding = projectedGroupEncoding evidence
        issued = projectedGroupConstructors evidence
        body = projectedBody (projectedGroupEncodingInput encoding)
        facts = extractPreparedFacts (pmModule prepared) [binding]
        uses = [PackageSymbolUse (varName binder) (idSymbol "value" binder) (lookupVarEnv identities binder)
               | binder <- topBinders binding ++ preparedReferencedIds facts ++ concatMap snd (preparedClosureCaptures facts)]
        staticReply (StaticReply _) = True
        staticReply _ = False
    reached binding = any ((`elementOfUniqSet` reachedUniques reach) . varUnique)
      (topBinders binding)
    projectComponent component = do
      interfaceBody <- maybe
        (throwError (InvalidPreparedRepresentation "package group lacks its defining interface byte witness"))
        pure (preparedComponentInterfaceBody component)
      let version = preparedComponentVersion component
          owner = fatOriginalOwner version
          (interface, core) = fatOriginalFingerprints version
          definingVersion = SHA256.hash $ toStrictByteString $
            CBOR.encodeListLen 5 <> CBOR.encodeString "TPPACKAGEDEFINING1"
            <> CBOR.encodeString (Text.pack (unitString (moduleUnit owner)))
            <> CBOR.encodeString (Text.pack (moduleNameString (moduleName owner)))
            <> CBOR.encodeString (Text.pack (show interface))
            <> CBOR.encodeString (Text.pack (show core))
      concat <$> traverse (projectModuleGroups owner definingVersion interfaceBody)
        (preparedComponentUnits component)
    projectModuleGroups owner definingVersion interfaceBody unit = do
      let prepared = preparedUnitModule unit
          selected = Map.fromDistinctAscList
            [ (ordinal,binding) | (ordinal, (binding,_)) <- preparedBindingsWithOrdinals prepared, reached binding ]
      known <- liftIO (preparedUnitProjections cache unit)
      let inherited = Map.mapMaybe reuse (Map.restrictKeys known (Map.keysSet selected))
      groups <- forM (projectPreparedModuleGroupResultsWithIdentities ExecutableTarget packageContext inherited
          identities (const 0) prepared (Just (Map.keysSet selected))) $ \(ordinal, _, outcome) -> do
        evidence <- liftEither outcome
        let group = projectedGroupWire evidence
        unless (all (isNothing . globalRequiredGeneration)
            (projectedGlobals (projectedBody group)))
          (throwError (InvalidPreparedRepresentation "package code captures a runtime generation"))
        pure (ordinal,ProjectedPackageGroup owner definingVersion interfaceBody evidence)
      let additions = Map.fromDistinctAscList
            [(ordinal,saved) | (ordinal,group) <- groups, Map.notMember ordinal inherited
            , Just binding <- [Map.lookup ordinal selected]
            , Just saved <- [donor prepared binding (projectedPackageEvidence group)]]
      liftIO (retainPreparedUnitProjections cache unit additions)
      pure [(reused,group,Map.lookup ordinal (if reused then known else additions))
           | (ordinal,group) <- groups, let reused = Map.member ordinal inherited]

-- The attachment identity is local to the worker. Independent projections
-- can have the same name and program bytes but different dependency selections.
newtype PackageTargetId = PackageTargetId Issuance.Unique deriving (Eq,Ord)

-- Keep the final program, its encoding and the digest behind read-only
-- accessors. Ordinary outputs only demand the bytes.
data PreparedPackageTarget = PreparedPackageTarget
  { attachedId :: !PackageTargetId
  , attachedName :: !Text
  , attachedProgram :: !WireProgram
  , attachedBytes :: BS.ByteString
  , attachedDigest :: BS.ByteString
  , attachedConstructors :: [IssuedConstructor]
  , attachedGraph :: !PackageGraph
  , attachedImports :: [SymbolIdentity]
  , attachedHomeImports :: [(Text, Text, Word, [SymbolIdentity])]
  , targetCurrentHomeGroups :: Set (String, String, Word)
  , attachedPriorHomeImports :: Map PriorHomeGroup [SymbolIdentity]
  , targetHistoricalHomeImports :: Map NativeGroupKey [SymbolIdentity]
  -- These are this target's reached uses, including uses with no package leaves.
  -- The stage-wide acquisition is not an executable root for every target.
  , attachedOriginalImports :: Map (WorldOriginalReference, SymbolIdentity) [SymbolIdentity]
  , attachedLocalHomeBindings :: Set SymbolIdentity
  }

packageTargetId :: PreparedPackageTarget -> PackageTargetId
packageTargetId = attachedId

packageTargetName :: PreparedPackageTarget -> Text
packageTargetName = attachedName

packageTargetProgram :: PreparedPackageTarget -> WireProgram
packageTargetProgram = attachedProgram

packageTargetProgramBytes :: PreparedPackageTarget -> BS.ByteString
packageTargetProgramBytes = attachedBytes

packageTargetProgramDigest :: PreparedPackageTarget -> BS.ByteString
packageTargetProgramDigest = attachedDigest

packageTargetConstructors :: PreparedPackageTarget -> [IssuedConstructor]
packageTargetConstructors target = attachedConstructors target ++ graphConstructors (attachedGraph target)

packageTargetYieldSites :: PreparedPackageTarget -> [Effect.YieldSite]
packageTargetYieldSites = graphYieldSites . attachedGraph

packageTargetGroups :: PreparedPackageTarget -> [ProjectedPackageGroup]
packageTargetGroups = graphGroups . attachedGraph

packageTargetDefinitions :: PreparedPackageTarget -> Map SymbolIdentity ProjectedGroup
packageTargetDefinitions = graphDefinitions . attachedGraph

packageTargetInterfaces :: PreparedPackageTarget -> Map Module BS.ByteString
packageTargetInterfaces = graphInterfaces . attachedGraph

packageTargetImportedOwners :: PreparedPackageTarget -> Set Module
packageTargetImportedOwners = graphImportedOwners . attachedGraph

packageTargetImports :: PreparedPackageTarget -> [SymbolIdentity]
packageTargetImports = attachedImports

packageTargetHomeImports :: PreparedPackageTarget -> [(Text, Text, Word, [SymbolIdentity])]
packageTargetHomeImports = attachedHomeImports

packageTargetPriorHomeImports :: PreparedPackageTarget -> Map PriorHomeGroup [SymbolIdentity]
packageTargetPriorHomeImports = attachedPriorHomeImports

packageTargetOriginalImports :: PreparedPackageTarget -> Map (WorldOriginalReference, SymbolIdentity) [SymbolIdentity]
packageTargetOriginalImports = attachedOriginalImports

packageTargetLocalHomeBindings :: PreparedPackageTarget -> Set SymbolIdentity
packageTargetLocalHomeBindings = attachedLocalHomeBindings

packageTargetCurrentHomeGroups :: PreparedPackageTarget -> Set (String, String, Word)
packageTargetCurrentHomeGroups = targetCurrentHomeGroups

packageTargetHistoricalHomeImports :: PreparedPackageTarget -> Map NativeGroupKey [SymbolIdentity]
packageTargetHistoricalHomeImports = targetHistoricalHomeImports

-- A recovery round retains one final-shaped projection and its attachment
-- basis. Entry contracts remain deferred until that round's demand is closed.
data PreparedPackageProjection = PreparedPackageProjection
  PreparedCandidate (Set SymbolIdentity) (Maybe StaticPackageGraph)
  ((WireProgram, [IssuedConstructor]) -> OriginalExternalDemand
    -> Map (WorldOriginalReference, SymbolIdentity) [SymbolIdentity]
    -> PackageTargetId -> PreparedPackageTarget)

packageProjectionGlobals :: PreparedPackageProjection -> [GlobalDecl]
packageProjectionGlobals (PreparedPackageProjection candidate _ _ _) = candidateGlobals candidate

packageProjectionGraph :: PreparedPackageProjection -> Maybe StaticPackageGraph
packageProjectionGraph (PreparedPackageProjection _ _ graph _) = graph

packageProjectionDemandSeeds :: PreparedPackageProjection -> [OriginalDemandSeed]
packageProjectionDemandSeeds (PreparedPackageProjection candidate localHome _ _) =
  [ExternalOriginalReference (globalIdentity global) | global <- candidateGlobals candidate
    , isNothing (globalRequiredGeneration global)]
    ++ map CurrentOriginalDefinition (Set.toAscList localHome)

attachPreparedPackageDemand :: PreparedPackageProjection -> OriginalExternalDemand
  -> Map (WorldOriginalReference, SymbolIdentity) [SymbolIdentity]
  -> IO (Either ProjectionError PreparedPackageTarget)
attachPreparedPackageDemand (PreparedPackageProjection candidate _ _ attach) demand originals =
  case finalizePreparedCandidate candidate of
    Left failure -> pure (Left failure)
    Right finalized -> do
      ticket <- PackageTargetId <$> Issuance.newUnique
      pure (Right (attach finalized demand originals ticket))

-- Preserve all defining uniques and module metadata, including for owners
-- whose executable view is empty. Only active groups supply recovery facts.
data PreparedHomeSelection = PreparedHomeSelection
  ProjectionContext PreparedHomeIndex (Set SymbolIdentity) [(PreparedModule, UniqSet Unique)]
  [(PreparedModule, (Map Word64 [ReferenceFact], [(Id, [Unique])]))] !(Maybe Module)

homeSelectionContext :: PreparedHomeSelection -> ProjectionContext
homeSelectionContext (PreparedHomeSelection context _ _ _ _ _) = context

homeSelectionWith :: ProjectionContext -> PreparedHomeIndex
  -> (PreparedModule -> UniqSet Unique -> PreparedModule) -> PreparedHomeSelection
homeSelectionWith context index select = PreparedHomeSelection context index
  (originalImportSymbols context) views facts Nothing
  where
    views = [(select prepared definitions,definitions)
      | (prepared,definitions) <- homeModuleDefinitions index]
    facts = [(prepared,preparedModuleRecoveryFacts context prepared)
      | (prepared,_) <- views, not (null (pmBindings prepared))]

prepareHomeSelection :: ProjectionContext -> PreparedHomeIndex -> PreparedHomeSelection
prepareHomeSelection context index = homeSelectionWith context index executableView
  where
    executableView prepared _
      | Map.null (projectionCurrentOriginals context) && Map.null (projectionRetainedGenerations context) = prepared
      | otherwise = filterPreparedBindings (keepPreparedTop context . fst) prepared

-- Admitted nonlocal groups are imports. Other available HOME bodies may
-- have been omitted or rejected, so an auxiliary or dependency that needs
-- one must still pass through ordinary recovery and its typed diagnostics.
prepareTargetHomeSelection :: Bool -> TargetProjectionScope -> ProjectionContext
  -> PreparedHomeIndex -> IO PreparedHomeSelection
prepareTargetHomeSelection timing scope basis index = do
  let context = basis {projectionCurrentOriginals = targetOriginalBindings scope}
      local = targetLocalBinders scope
      selected = indexedHomeUniques (Set.toList local) index
      select prepared definitions
        | disjointUniqSets definitions selected = emptyPreparedBindingView prepared
        | otherwise = filterPreparedBindings (isLocal . fst) prepared
      isLocal binding = any ((`elementOfUniqSet` selected) . varUnique) (topBinders binding)
        && keepPreparedTop context binding
      narrowed@(PreparedHomeSelection _ _ imported _ facts _) = homeSelectionWith context index select
      uncovered identity = identity `Set.notMember` local && identity `Set.notMember` imported
        && Map.notMember identity (projectionRetainedGenerations context)
      fallback = any (\aux -> uncovered aux && any (Map.member aux) (homeSeedIndexes index))
          (projectionAuxiliaryRoots context)
        || or [uncovered identity | (_,(_,edges)) <- facts, (_,uses) <- edges, unique <- uses
              , Just identity <- [lookupUFM_Directly (homeTopIdentities index) unique]]
  (chosen,expanded) <- case privateTargetEntries scope of
    Nothing -> pure (if fallback then prepareHomeSelection context index else narrowed, fallback)
    Just entries -> do
      let entry = projectionEntry context
          owner = symbolOwner entry
      driver <- case filter ((==owner) . pmModule) (indexedHomeModules index) of
        [prepared] | take 1 entries == [entry] -> pure prepared
        _ -> throwIO (TargetRootWithoutCurrentGroup entry)
      let localNames = preparedTopIdentityBindings [driver]
          localSymbols = Set.fromList (Map.elems localNames)
      forM_ entries $ \root -> unless (Set.member root localSymbols) $
        throwIO (TargetRootWithoutCurrentGroup root)
      forM_ (Map.toList localNames) $ \(name,identity) ->
        when (symbolOwner identity /= owner || Map.member name (projectionCurrentOriginals context)
            || Map.member identity (projectionRetainedGenerations context)) $
          throwIO (NativeInventoryBinderConflict identity)
      let driverOnly prepared _
            | pmModule prepared == owner = prepared
            | otherwise = emptyPreparedBindingView prepared
          PreparedHomeSelection _ _ originals views active _ = homeSelectionWith context index driverOnly
      pure (PreparedHomeSelection context index originals views active (Just owner), False)
  when timing $ do
    let PreparedHomeSelection _ _ _ _ active _ = chosen
    emitCount timing "prepared_recover_home_groups" (fromIntegral (sum
      [length (pmBindings prepared) | (prepared,_) <- active]))
    emitCount timing "prepared_recover_home_owners" (fromIntegral (length active))
    emitCount timing "prepared_recover_home_scope_fallback" (if expanded then 1 else 0)
  pure chosen

-- The immutable HOME graph has no reached roots yet. Targets and replacement
-- rounds start from these same facts, never from a sibling's visited groups.
homeRecoveryBasis :: PreparedHomeSelection
  -> (ProjectionContext, PreparedHomeIndex, PreparedReachability, PreparedReferenceWorklist)
homeRecoveryBasis (PreparedHomeSelection context index _ views facts _) =
  (context, index, initialReach, initialReferences)
  where
    definitions = foldl' unionUniqSets emptyUniqSet (map snd views)
    initialReach = admitReachFacts [] [edges | (_,(_,edges)) <- facts]
      (emptyPreparedReachability {admittedTops = definitions})
    initialReferences = admitPreparedReferenceUnits
      [(prepared,refs) | (prepared,(refs,_)) <- facts] emptyPreparedReferenceWorklist

originalImportSymbols :: ProjectionContext -> Set SymbolIdentity
originalImportSymbols = Set.fromList . Map.elems . projectionCurrentOriginals

-- Issued once for the selected package groups. Occurrence order and any
-- repeated imports stay on the groups. These indexes answer set-valued
-- questions about that exact graph during executable attachment.
data PackageGraph = PackageGraph
  { graphGroups :: ![ProjectedPackageGroup]
  , graphGroupCount :: !Int
  , graphDefinitions :: !(Map SymbolIdentity ProjectedGroup)
  , graphInterfaces :: !(Map Module BS.ByteString)
  , graphImportedOwners :: !(Set Module)
  , graphConstructors :: [IssuedConstructor]
  , graphYieldSites :: [Effect.YieldSite]
  }

issuePackageGraph :: [ProjectedPackageGroup] -> ExceptT ProjectionError IO PackageGraph
issuePackageGraph groups = do
  let products = map (projectedGroupEncodingInput . projectedPackageEncoding) groups
      exports = [(symbol,group) | group <- products, symbol <- projectedBinders group]
      definitions = Map.fromList exports
      imported = Set.fromList
        [symbolOwner (globalIdentity global) | group <- products, global <- projectedGlobals (projectedBody group)]
      -- Component issuance has already refused repeated owners. Every group
      -- from one component uses the same defining interface byte witness.
      interfaces = Map.fromList
        [(projectedPackageModule group, projectedPackageInterfaceSha256 group) | group <- groups]
  unless (length exports == Map.size definitions)
    (throwError (InvalidPreparedRepresentation "package products repeat an exported binder"))
  pure $! PackageGraph groups (length groups) definitions interfaces imported
    (concatMap projectedPackageConstructors groups) (concatMap projectedPackageYieldSites groups)

-- Only an exact PackageExpansion may return this graph. The expansion owns
-- the live unit checks, root types, reachability and package authorities.
-- The projection additionally owns the wire envelope, all assigned spellings
-- and the absence of HOME, Original and retained aliases at every symbol use.
data StaticPackageGraph = StaticPackageGraph
  { staticEnvelope :: !ProgramEnvelope
  , staticAuthorities :: !PackageAuthorities
  , staticOwners :: !(Set Module)
  , staticIdentities :: !(VarEnv SymbolIdentity)
  , staticNames :: !(Map Name ())
  , staticSymbols :: !(Map SymbolIdentity ())
  , staticGraph :: !PackageGraph
  }

packageEnvelope :: ProjectionContext -> ProgramEnvelope
packageEnvelope context = ProgramEnvelope schemaVersion (projectionProfile context)
  (projectionToolchain context) executionAbiVersion (projectionTarget context)

matchesStaticGraph :: ProjectionContext -> PreparedHomeIndex -> StaticPackageGraph -> Bool
matchesStaticGraph context index graph =
  staticEnvelope graph == packageEnvelope context
  && staticAuthorities graph == packageProjectionAuthorities context
  && Map.null (homeStableSpellings index)
  && Set.disjoint (homeDefiningOwners index) (staticOwners graph)
  && Map.disjoint (indexedHomeNames index) (staticNames graph)
  && Map.disjoint (projectionCurrentOriginals context) (staticNames graph)
  && Map.disjoint (projectionRetainedGenerations context) (staticSymbols graph)

issueStaticGraph :: ProjectionContext -> PreparedHomeIndex -> [PreparedModule] -> Set Module
  -> VarEnv SymbolIdentity -> PackageGraph -> [PackageGroupDonor] -> Maybe StaticPackageGraph
issueStaticGraph context index modules owners identities graph donors
  | all (null . pmSiteRejections) modules, matchesStaticGraph context index result = Just result
  | otherwise = Nothing
  where
    -- The unfiltered package tops and stable spellings participate in identity
    -- assignment even when demand omits their bodies. Disjoint HOME names and
    -- owners make the combined assignment the union of the two separate ones.
    uses = concat [references | PackageGroupDonor _ references _ _ <- donors]
    names = Map.fromList ([(name,()) | PackageSymbolUse name _ _ <- uses]
      ++ [(name,()) | prepared <- modules, name <- Map.keys (pmStableTopSpellings prepared)]
      ++ [(varName binder,()) | prepared <- modules, (binding,_) <- pmBindings prepared, binder <- topBinders binding])
    symbols = Map.fromList
      [(symbol,()) | PackageSymbolUse _ raw mapped <- uses, symbol <- raw : maybe [] pure mapped]
    result = StaticPackageGraph (packageEnvelope context) (packageProjectionAuthorities context)
      owners (identities `minusUFM` homeTopIdentities index) names symbols graph

projectPreparedPackageProjection :: PreparedBodyCache -> HscEnv -> [HostBindingRepresentation] -> Text
  -> PreparedHomeSelection
  -> [PreparedComponents] -> [PreparedComponents] -> PreparedReachability -> Maybe StaticPackageGraph
  -> IO (Either ProjectionError PreparedPackageProjection)
projectPreparedPackageProjection cache env hostBindings targetName
    (PreparedHomeSelection basis index originalIdentities views _ private) extraHome components reach offered = runExceptT $ do
  let context = basis {projectionEntry = (projectionEntry basis) {symbolOccurrence = targetName}}
      recoveredHome = concatMap preparedComponentModules extraHome
      home = indexedHomeModules index ++ recoveredHome
      -- A reached terminal may be the sole reason to retain this module's
      -- context even though its executable binding view is empty.
      selectedHome = [filterPreparedBindings reachable prepared
        | (prepared,definitions) <- views, not (disjointUniqSets definitions (reachedUniques reach))]
        ++ [filterPreparedBindings reachable prepared
           | prepared <- recoveredHome, any reachable (pmBindings prepared)]
      reachable (binding, _) = any
        ((`elementOfUniqSet` reachedUniques reach) . varUnique) (topBinders binding)
      homeUnitIds = hsc_all_home_unit_ids env
      isHomeUnit modul = toUnitId (moduleUnit modul) `Set.member` homeUnitIds
      homeModulePairs = Set.fromList
        [ (Text.pack (unitString (moduleUnit (pmModule prepared)))
          , Text.pack (moduleNameString (moduleName (pmModule prepared))))
        | prepared <- home ]
      isPackageImportIdentity identity =
        identity `Set.notMember` originalIdentities
          && (symbolUnit identity, symbolModule identity) `Set.notMember` homeModulePairs
          && toUnitId (moduleUnit (symbolOwner identity)) `Set.notMember` homeUnitIds
      isPackageImport global =
        isNothing (globalRequiredGeneration global)
          && isPackageImportIdentity (globalIdentity global)
  (graph,modules,identities,checkpoint) <- case offered of
    Just issued | null extraHome && matchesStaticGraph context index issued -> do
      liftIO $ do
        timing <- readTimingEnabled
        emitCount timing "package_projection.held_groups" (fromIntegral (graphGroupCount (staticGraph issued)))
      pure (staticGraph issued,home,homeTopIdentities index `plusUFM` staticIdentities issued,offered)
    _ -> do
      let packageModules = concatMap preparedComponentModules components
          packageOwners = Set.fromList (map pmModule packageModules)
          assigned = extendHomeIdentities index (recoveredHome ++ packageModules)
      unless (all ((`Set.notMember` packageOwners) . pmModule) home)
        (throwError (InvalidPreparedRepresentation "package target repeats a defining owner as local code"))
      (products,donors) <- projectPreparedPackageGroupsWithIdentities cache context components reach assigned
      issued <- issuePackageGraph products
      let held | null extraHome = donors >>= issueStaticGraph context index packageModules packageOwners assigned issued
               | otherwise = Nothing
      pure (issued,home ++ packageModules,assigned,held)
  let imported = graphDefinitions graph
  PreparedProjection checkedContext selected checkedIdentities <-
    liftEither (finishProjection context modules identities selectedHome)
  candidate <- liftEither $ projectPreparedCandidateWithImports (WholeProgramScope originalIdentities imported) hostBindings
    checkedContext selected checkedIdentities
  -- Only definitions duplicated in issued HOME products seed their native
  -- groups. A private target closes its own tops and imports support directly.
  localHomeBindings <- case private of
    Nothing -> pure (Set.fromList
      [identity | identity <- candidateBindingIdentities candidate, isHomeUnit (symbolOwner identity)])
    Just owner -> do
      unless (null extraHome && all ((==owner) . symbolOwner) (candidateBindingIdentities candidate)
          && all ((/=owner) . symbolOwner . globalIdentity) (candidateGlobals candidate)) $
        throwError (InvalidPreparedRepresentation "private target did not close precisely over its driver")
      pure Set.empty
  let attach (target, constructors) demand originalImports ticket =
        let targetImports = [globalIdentity global | global <- programGlobals target, isPackageImport global]
            program = omitAbsentArguments targetImports imported target
            bytes = encodeWireProgram program
        in PreparedPackageTarget ticket targetName program bytes (SHA256.hash bytes) constructors graph targetImports
          (originalExternalHomeImports demand) (originalExternalHomeGroups demand)
          (originalExternalPriorHomeGroups demand) (originalExternalHistoricalHomeImports demand)
          originalImports localHomeBindings
  pure (PreparedPackageProjection candidate localHomeBindings checkpoint attach)

-- Native calls carry the resolved package product and a concrete import
-- contract. An unused lifted formal can take the ABI's existing rubbish value.
-- Do this only on the entry, after projection, so recovery, source and site
-- obligations (including imports made solely by a discarded proof) stay intact.
omitAbsentArguments :: [SymbolIdentity] -> Map SymbolIdentity ProjectedGroup -> WireProgram -> WireProgram
omitAbsentArguments roots selected program
  | Map.null calls = program
  | otherwise = program { programBindings = map rewriteEntry (programBindings program) }
  where
    packages = Set.fromList roots
    signaturesById = Seq.fromList (programSignatures program)
    signature (SignatureId index) = Seq.lookup (fromIntegral index) signaturesById
    -- Inspect only directly called exports. The package index already proves
    -- uniqueness for this target before the projection can be attached.
    calls = Map.fromList
      [ (GlobalId index,(slot,ignored))
      | (index,global) <- zip [0..] (programGlobals program)
      , let symbol = globalIdentity global
      , Set.member symbol packages
      , globalRep global == LiftedRefRep, globalRequiredEvaluated global
      , isNothing (globalRequiredGeneration global)
      , Just slot <- [globalEntrySignature global], Just contract <- [signature slot]
      , Returns{} <- [signatureResults contract], LiftedRefRep `elem` signatureArguments contract
      , Just group <- [Map.lookup symbol selected], projectedBinders group == [symbol]
      , let body = projectedBody group
      , projectedEnvelope body == programEnvelope program
      , [NonRecursive (TopBinding name (HeapBinding _ (Function (SignatureId sig) args [] expr)))]
          <- [projectedBindings body], name == symbol
      , Seq.lookup (fromIntegral sig) (Seq.fromList (projectedSignatures body)) == Just contract
      , let reps = signatureArguments contract
      , length args == length reps
      , let used = execState (visitArguments Map.empty Set.empty expr) Map.empty
            ignored = zipWith (\arg rep -> rep == LiftedRefRep && Map.notMember arg used) args reps
      ]
    rewriteEntry (NonRecursive (TopBinding name (HeapBinding value rhs)))
      | value == programEntry program = NonRecursive (TopBinding name (HeapBinding value (rewrite rhs)))
    rewriteEntry group = group
    rewrite (Thunk sig policy captures expr) = Thunk sig policy captures (run expr)
    rewrite (Function sig args captures expr) = Function sig args captures (run expr)
    rewrite rhs = rhs
    run expr = evalState (visitArguments calls Set.empty expr) Map.empty

-- Value ids are unique in a projection. An ordinary use anywhere, including
-- a capture or a join, wins over every absent use of the same value.
data ArgumentUse = AbsentOnly | Referenced deriving (Eq,Ord)

visitArguments :: Map GlobalId (SignatureId,[Bool]) -> Set ValueId -> Expr
  -> State (Map ValueId ArgumentUse) Expr
visitArguments calls closed = walk
  where
    record :: ArgumentUse -> ValueId -> State (Map ValueId ArgumentUse) ()
    record use value = modify' (Map.insertWith max value use)
    ref (Local value) = record Referenced value
    ref (Global _) = pure ()
    atom (Ref value) = ref value
    atom _ = pure ()
    argument True (Ref (Local value)) | Set.member value closed =
      record AbsentOnly value >> pure (Rubbish LiftedRefRep)
    argument _ value = atom value >> pure value
    walk expr = case expr of
      Call callee@(Ref (Global global)) slot args
        | not (Set.null closed), Just (expected,ignored) <- Map.lookup global calls
        , slot == expected, length args == length ignored ->
            Call callee slot <$> zipWithM argument ignored args
      Call callee _ args -> refs (callee:args)
      Return args -> refs args
      Enter callee _ -> refs [callee]
      Operation _ args -> refs args
      Construct _ args -> refs args
      Jump _ args -> refs args
      Case scrutinee value result kind alternatives ->
        Case <$> walk scrutinee <*> pure value <*> pure result <*> pure kind <*> traverse alt alternatives
      LetJoins joins' body -> LetJoins <$> group joinBinding joins' <*> walk body
      Let (NonRecursive binding@(HeapBinding value (Thunk _ _ [] _))) body -> do
        body' <- visitArguments calls (Set.insert value closed) body
        use <- gets (Map.lookup value)
        if use == Just AbsentOnly then pure body'
          else (\binding' -> Let (NonRecursive binding') body') <$> heap binding
      Let bindings body -> Let <$> group heap bindings <*> walk body
      where refs args = mapM_ atom args >> pure expr
    alt (Alternative pattern' values' body) = Alternative pattern' values' <$> walk body
    joinBinding (JoinBinding name sig args body) = JoinBinding name sig args <$> walk body
    group :: (a -> State (Map ValueId ArgumentUse) a) -> Group a -> State (Map ValueId ArgumentUse) (Group a)
    group f (NonRecursive binding) = NonRecursive <$> f binding
    group f (Recursive bindings) = Recursive <$> traverse f bindings
    heap (HeapBinding value rhs) = HeapBinding value <$> case rhs of
      Function sig args captures body -> mapM_ ref captures >> Function sig args captures <$> walk body
      Thunk sig policy captures body -> mapM_ ref captures >> Thunk sig policy captures <$> walk body
      Constructor _ args -> mapM_ atom args >> pure rhs
      Bytes _ -> pure rhs

-- The exact compiler Names travel with their stable full-owner identities.
-- Filtering groups before assigning private spellings would change collisions.
preparedTopIdentityBindings :: [PreparedModule] -> Map Name SymbolIdentity
preparedTopIdentityBindings = indexedHomeNames . prepareHomeIndex

-- | Corpus tooling enumerates the same identities that projection resolves,
-- before any target filtering. Preserve module/binding emission order and never
-- infer STG names from artifact filenames.
preparedTopIdentities :: [PreparedModule] -> Either ProjectionError [SymbolIdentity]
preparedTopIdentities modules = traverse identityOf
  [ binder
  | prepared <- modules
  , (binding, _) <- pmBindings prepared
  , binder <- topBinders binding
  ]
  where
    identities = buildTopIdentityMap modules
    identityOf binder = maybe
      (Left (UnsupportedPreparedShape "top binder missing from complete identity map"))
      Right (lookupVarEnv identities binder)

projectPreparedWithTopSymbols :: ProjectionContext -> [PreparedModule]
  -> VarEnv SymbolIdentity -> Either ProjectionError (WireProgram, [IssuedConstructor])
projectPreparedWithTopSymbols = projectPreparedWithHostBindings []

-- Only the executable target retains bound host representations. Ordinary
-- original module products keep their own executable constructor inventory.
projectPreparedWithHostBindings :: [HostBindingRepresentation] -> ProjectionContext
  -> [PreparedModule] -> VarEnv SymbolIdentity
  -> Either ProjectionError (WireProgram, [IssuedConstructor])
projectPreparedWithHostBindings hostBindings context modules topIdentityMap =
  projectPreparedCandidateWithHostBindings hostBindings context modules topIdentityMap
    >>= finalizePreparedCandidate

-- The candidate keeps its entry checks paired with the exact emitted program.
-- Package recovery may inspect globals, but cannot publish an unchecked body.
data PreparedCandidate = PreparedCandidate WireProgram [IssuedConstructor] [ProjectionError] [SymbolIdentity]

candidateGlobals :: PreparedCandidate -> [GlobalDecl]
candidateGlobals (PreparedCandidate program _ _ _) = programGlobals program

candidateBindingIdentities :: PreparedCandidate -> [SymbolIdentity]
candidateBindingIdentities (PreparedCandidate _ _ _ bindings) = bindings

finalizePreparedCandidate :: PreparedCandidate -> Either ProjectionError (WireProgram, [IssuedConstructor])
finalizePreparedCandidate (PreparedCandidate program constructors failures _) = case failures of
  failure : _ -> Left failure
  [] -> Right (program, constructors)

projectPreparedCandidateWithHostBindings :: [HostBindingRepresentation] -> ProjectionContext
  -> [PreparedModule] -> VarEnv SymbolIdentity -> Either ProjectionError PreparedCandidate
projectPreparedCandidateWithHostBindings bindings context =
  projectPreparedCandidateWithImports (WholeProgramScope (originalImportSymbols context) Map.empty)
    bindings context

projectPreparedCandidateWithImports :: PreparedTopScope -> [HostBindingRepresentation]
  -> ProjectionContext -> [PreparedModule] -> VarEnv SymbolIdentity
  -> Either ProjectionError PreparedCandidate
projectPreparedCandidateWithImports scope hostBindings context modules topIdentityMap = do
  boundJsonAuthority <- foldM admitJsonAuthority (projectionJsonAuthority context)
    (mapMaybe hostBindingRepresentationJsonAuthority hostBindings)
  let initial = PState 0 0 emptyVarEnv emptyVarEnv emptyVarEnv topIdentityMap Map.empty [] Map.empty
        0 0 0 0 emptyVarEnv Seq.empty (unionIdentityResolvers (map pmIdentityResolver modules)) Map.empty Seq.empty Seq.empty Map.empty Map.empty Map.empty Seq.empty Seq.empty Map.empty (projectionTarget context)
        (projectionRetainedGenerations context) (Set.fromList
          [ (Text.pack (unitString (moduleUnit (pmModule prepared))),
             Text.pack (moduleNameString (moduleName (pmModule prepared))))
          | prepared <- modules, pmCoverage prepared == CompleteSourceModule ])
        (projectionFormattingAuthority context) (projectionTimeAuthority context)
        boundJsonAuthority
        (projectionTextUnit context)
        scope
        ExecutableTarget DeferredEntryContracts [] []
      -- An executable import's own top-level definition is never walked:
      -- 'homeModules'/'topIdentityMap' above still see the real, unfiltered
      -- module set (so a same-name internal identity cannot borrow home-module
      -- standing from the retained one), but nothing here recovers its body.
      projectable = map (dropRetainedTops context) modules
  refuseUnelaboratedIntrinsics modules projectable
  ((bindingGroups, programTypes, programSites, programConstructorReplies, programJsonLayout), final) <- runStateT
    (do evidence <- lift (traverse preparedEvidence projectable)
        auxiliary <- validatePreparedEvidence context projectable evidence
          (concatMap hostBindingRepresentationConstructors hostBindings)
        preallocate projectable
        groups <- concat <$> mapM projectModule projectable
        (types, sites, verbSites, _, _) <-
          lowerPreparedEvidence emptyReplyRecipeCache projectable evidence auxiliary
        hostJsonLayout <- lowerHostBindings hostBindings
        jsonLayout <- case hostJsonLayout of
          Just layout -> pure (Just layout)
          Nothing -> lowerJsonLayout projectable
        pure (groups, types, sites, verbSites, jsonLayout)) initial
  entryTop <- maybe (Left (MissingPreparedEntry (projectionEntry context)))
    pure (findTop bindingGroups)
  let entry = topValue entryTop
      TopBinding _ entryBinding = entryTop
  case heapBindingRhs entryBinding of
    Function signature _ _ _
      | SignatureId index <- signature
      , (signatureResults <$> Seq.lookup (fromIntegral index) (signatures final))
          == Just CallerResult ->
          Left (InvalidPreparedRepresentation "program entry requires a concrete result contract")
    _ -> pure ()
  let program = WireProgram
        { programEnvelope = ProgramEnvelope schemaVersion (projectionProfile context)
            (projectionToolchain context) executionAbiVersion (projectionTarget context)
        , programSignatures = toList (signatures final)
        , programGlobals = toList (globalDecls final)
        , programConstructors = toList (constructorDecls final)
        , programOperations = toList (operationDecls final)
        , programBindings = map NonRecursive (reverse (implicitTops final)) ++ bindingGroups
        , programEntry = entry
        , programTypes = programTypes
        , programSites = programSites
        , programConstructorReplies = programConstructorReplies
        , programJsonLayout = programJsonLayout
        }
  pure (PreparedCandidate program (map fst (toList (constructors final)))
    (reverse (entryContractFailures final))
    [symbol | group <- bindingGroups, TopBinding symbol _ <- case group of
      NonRecursive binding -> [binding]
      Recursive bindings -> bindings])
  where
    admitJsonAuthority Nothing authority = pure (Just authority)
    admitJsonAuthority (Just selected) authority
      | selected == authority = pure (Just selected)
      | otherwise = Left (InvalidPreparedRepresentation "bound JSON authority differs from target projection")
    topValue (TopBinding _ binding) = heapBindingId binding
    findTop = foldr findGroup Nothing
    findGroup group found = case filter
      ((== projectionEntry context) . topSymbol) (groupItems group) of
      top : _ -> Just top
      [] -> found
    groupItems (NonRecursive top) = [top]
    groupItems (Recursive tops) = tops
    topSymbol (TopBinding symbol _) = symbol

-- Complete host representations do not depend on executable constructor
-- reachability. JSON roles come directly from that same admitted authority.
lowerHostBindings :: [HostBindingRepresentation] -> P (Maybe (JsonLayout ConstructorId))
lowerHostBindings = foldM lower Nothing
 where
  lower prior representation = case hostBindingRepresentationJsonAuthority representation of
    Just authority -> do
      layout <- traverse internConstructor (jsonAuthorityLayout authority)
      case prior of
        Just selected | selected /= layout ->
          failShape "bound JSON representations have conflicting constructor roles"
        _ -> pure (Just layout)
    Nothing -> do
      mapM_ internConstructor (hostBindingRepresentationConstructors representation)
      pure prior

-- JSON operations, structural answers and host mounts consume authenticated
-- roles. A host carrier can have a Value root without constructing a Value or
-- declaring a site, so its binder type must also retain the layout. Unrelated
-- original groups need neither the roles nor their constructor declarations.
lowerJsonLayout :: [PreparedModule] -> P (Maybe (JsonLayout ConstructorId))
lowerJsonLayout modules = do
  authority <- gets jsonAuthority
  case authority of
    Nothing -> pure Nothing
    Just owner -> do
      emittedOperations <- gets operationDecls
      admittedConstructors <- gets constructors
      let layout = jsonAuthorityLayout owner
          needsOperations = any (isJsonOperation . operationIdentity) emittedOperations
          needsConstructors = any
            (isJust . jsonValueLayoutForType owner . dataConOrigResTy . issuedDataCon . fst)
            admittedConstructors
          needsHostRoot = any (isValueResult owner)
            [ binder | prepared <- modules, (binding, _) <- pmBindings prepared
                     , binder <- topBinders binding ]
      if needsOperations || needsConstructors || needsHostRoot
        then Just <$> traverse internConstructor layout
        else pure Nothing
 where
  isJsonOperation Schema.JsonDecodeIdentity{} = True
  isJsonOperation Schema.JsonEncodeIdentity = True
  isJsonOperation _ = False
  isValueResult authority binder =
    let (_, _, body) = tcSplitSigmaTy (varType binder)
        result = snd (splitFunTys body)
    in isJust (jsonValueLayoutForType authority (unwrapType result))

-- | Project only the supplied top-level closure reachable from the selected
-- entry. Package imports remain explicit globals for atomic linking. This
-- avoids rejecting unrelated polymorphic bindings while retaining every
-- supplied top-level dependency of the entry.
projectPreparedTarget :: ProjectionContext -> [PreparedModule] -> Either ProjectionError WireProgram
projectPreparedTarget context modules =
  fst <$> projectPreparedTargetWithConstructors context modules

-- | The shared artifact writer needs the exact GHC constructors admitted by
-- projection, including site-only evidence and generated settlement values.
-- Return them from the same transaction that produced the wire declarations.
projectPreparedTargetWithConstructors :: ProjectionContext -> [PreparedModule]
  -> Either ProjectionError (WireProgram, [IssuedConstructor])
projectPreparedTargetWithConstructors context modules =
  prepareProjection context modules >>= projectSelected

-- | Selection retains the exact context and identity map that authorized it.
-- Its binding lists are forced here so selection work is not charged to
-- lowering later.
data PreparedProjection = PreparedProjection ProjectionContext [PreparedModule] (VarEnv SymbolIdentity)

prepareProjection :: ProjectionContext -> [PreparedModule]
  -> Either ProjectionError PreparedProjection
prepareProjection _ [] = Left (UnsupportedPreparedShape "execution program has no modules")
prepareProjection context modules =
  let (identities, selected) = selectPreparedTarget context modules
  in finishProjection context modules identities selected

-- | Recovery already closed these exact modules under the target's seeds.
-- Keep identity assignment over every live top: filtering first would change
-- collision suffixes and the standing of retained definitions.
prepareProjectionWithReachability :: ProjectionContext -> [PreparedModule]
  -> PreparedReachability -> Either ProjectionError PreparedProjection
prepareProjectionWithReachability _ [] _ =
  Left (UnsupportedPreparedShape "execution program has no modules")
prepareProjectionWithReachability context modules reach =
  finishProjection context modules (buildTopIdentityMap modules)
    [ filterPreparedBindings isReachable prepared
    | prepared <- modules
    , any isReachable (pmBindings prepared)
    ]
  where
    isReachable (binding, _) = any
      ((`elementOfUniqSet` reachedUniques reach) . varUnique)
      (topBinders binding)

-- Component-backed package owners retain their one declaring context and one
-- site arena. Projection walks their units directly, in canonical owner/group
-- order; no growing prepared module aggregate is required.
prepareComponentProjectionWithReachability :: ProjectionContext -> [PreparedModule]
  -> [PreparedComponents] -> PreparedReachability -> Either ProjectionError PreparedProjection
prepareComponentProjectionWithReachability context home components reach
  | length owners /= Set.size (Set.fromList owners) =
      Left (InvalidPreparedRepresentation "component projection repeats a defining owner")
  | otherwise = prepareProjectionWithReachability context
      (home ++ concatMap preparedComponentModules components) reach
  where owners = map (fatOriginalOwner . preparedComponentVersion) components

-- A rejected call leaves the intrinsic reachable. Its own placeholder may
-- have a refusal too, even when the author only needs a type annotation.
-- Prefer the authored cause independently of module order.
checkSiteRejections :: ProjectionContext -> [(PreparedModule, SiteRejection)]
  -> Either ProjectionError ()
checkSiteRejections context sites =
  case authored ++ intrinsics of
    [] -> pure ()
    (_, rejection) : _ -> Left (RejectedTypedSite (Text.pack (srMessage rejection)))
  where
    (intrinsics, authored) = partition
      (\(prepared, rejection) -> preparedRejectsIntrinsic prepared (srBinder rejection))
      (filter (not . skippedFromRecovery context . srBinder . snd) sites)

finishProjection :: ProjectionContext -> [PreparedModule] -> VarEnv SymbolIdentity
  -> [PreparedModule] -> Either ProjectionError PreparedProjection
finishProjection context modules identities selected =
  let bindingCount = sum [length (pmBindings prepared) | prepared <- selected]
      reachable = mkUniqSet [ varUnique binder | prepared <- selected
        , (binding, _) <- pmBindings prepared, binder <- topBinders binding ]
  in bindingCount `seq` identities `seq` do
       checkSiteRejections context
         [(prepared, rejection) | prepared <- modules, rejection <- pmSiteRejections prepared
           , elementOfUniqSet (varUnique (srBinder rejection)) reachable]
       pure (PreparedProjection context selected identities)

projectSelected :: PreparedProjection -> Either ProjectionError (WireProgram, [IssuedConstructor])
projectSelected = projectSelectedWithHostBindings []

-- The opaque representations were admitted from the same stabilized binding
-- types used to publish the session interface and host-authority tags.
projectSelectedWithHostBindings :: [HostBindingRepresentation] -> PreparedProjection
  -> Either ProjectionError (WireProgram, [IssuedConstructor])
projectSelectedWithHostBindings bindings (PreparedProjection context selected identities) =
  projectPreparedWithHostBindings bindings context selected identities

-- Original native groups can add package roots after executable projection.
-- Only finalization of the candidate admits the captured entry contracts.
projectSelectedCandidateWithHostBindings :: [HostBindingRepresentation] -> PreparedProjection
  -> Either ProjectionError PreparedCandidate
projectSelectedCandidateWithHostBindings bindings (PreparedProjection context selected identities) =
  projectPreparedCandidateWithHostBindings bindings context selected identities

preparedModuleRecoveryFacts :: ProjectionContext -> PreparedModule
  -> (Map Word64 [ReferenceFact], [(Id, [Unique])])
preparedModuleRecoveryFacts context prepared = recoveryFacts context
  (preparedReferenceGroups (pmModule prepared) (map fst (pmBindings prepared)))

packageProjectionAuthorities :: ProjectionContext -> PackageAuthorities
packageProjectionAuthorities context = PackageAuthorities (projectionFormattingAuthority context)
      (projectionTimeAuthority context) (strictMap jsonAuthorityModules (projectionJsonAuthority context))
      (strictMap (\(TextUnitAuthority unit) -> unit) (projectionTextUnit context))
  where
    strictMap _ Nothing = Nothing
    strictMap f (Just value) = Just $! f value

preparedUnitRecoveryFacts :: ProjectionContext -> PreparedUnit
  -> (Map Word64 [ReferenceFact], [(Id, [Unique])])
preparedUnitRecoveryFacts context = recoveryFacts context . preparedUnitReferences

-- A retained first member still names its recursive group. Only its own
-- outgoing edges disappear; the other members keep their dependencies.
recoveryFacts :: ProjectionContext -> PreparedReferenceGroups
  -> (Map Word64 [ReferenceFact], [(Id, [Unique])])
recoveryFacts context raw =
  (Map.fromList [(getKey (varUnique first), concat [refs | (_,_,refs) <- members])
                | members@((first,_,_) : _) <- groups],
   [(binder,edges) | members <- groups, (binder,edges,_) <- members])
  where
    groups = map (map select) raw
    select member@(binder,_,_)
      | skippedFromRecovery context binder = (binder,[],[])
      | otherwise = member

preparedModuleReferenceFacts :: ProjectionContext -> PreparedModule -> Map Word64 [ReferenceFact]
preparedModuleReferenceFacts context = fst . preparedModuleRecoveryFacts context

-- Compiler surface definitions are placeholders. Only the elaborator's
-- admitted sites may execute; a surviving surface Name is never ordinary code.
refuseUnelaboratedIntrinsics
  :: [PreparedModule] -> [PreparedModule]
  -> Either ProjectionError ()
refuseUnelaboratedIntrinsics admitted selected = case
    [ binder | prepared <- selected
      , (binding,_) <- pmBindings prepared
      , binder <- topBinders binding ++ preparedReferencedIds
          (extractPreparedFacts (pmModule prepared) [binding])
      , any (\owner -> preparedRejectsIntrinsic owner binder) admitted ] of
  binder : _ -> Left (UnelaboratedCompilerIntrinsic (preparedRootIdentity binder))
  [] -> Right ()

-- | Cross-module combination for 'preparedTargetReferences': the external
-- value references of every binding group @kept@ selects, minus the ones
-- @defined@ says this closure already supplies. Each module is paired with its
-- own 'preparedModuleReferenceFacts' (possibly memoized by the caller);
-- pairing by position keeps two prepared copies of one owner distinct. Groups
-- are walked in module and binding order, so the result equals recomputing the
-- facts over the kept bindings.
--
-- @defined@ is the caller's, for the same reason @kept@ is: recovery carries a
-- monotone set of admitted tops across its rounds
-- ('PreparedReachability') rather than rebuilding it per round.
combinePreparedTargetReferences :: ProjectionContext -> UniqSet Unique
  -> (CgStgTopBinding -> Bool) -> [(PreparedModule, Map Word64 [ReferenceFact])]
  -> [Id]
combinePreparedTargetReferences context defined kept entries =
  let referenced = [ fact | (prepared, facts) <- entries
        , (binding, _) <- pmBindings prepared
        , kept binding
        , firstBinder : _ <- [topBinders binding]
        , fact <- Map.findWithDefault [] (getKey (varUnique firstBinder)) facts
        , not (elementOfUniqSet (varUnique (referenceBinder fact)) defined)
        -- An executable import is resolved by generation, never by pulling
        -- its defining module's source into this program's recovery closure.
        , isNothing (Map.lookup (referenceSymbol fact)
            (projectionRetainedGenerations context)) ]
  in Map.elems (Map.fromList
       [(referenceSymbol fact, referenceBinder fact) | fact <- referenced])

-- Immutable group facts are indexed once as units arrive. Target discovery
-- examines only newly reached tops and groups whose definitions just arrived.
data PreparedReferenceWorklist = PreparedReferenceWorklist
  { referenceGroupOf :: Map Word64 Word64
  , referenceGroupTops :: Map Word64 [Unique]
  , referenceGroupBodies :: Map Word64 [ReferenceFact]
  , referenceNewGroups :: Set.Set Word64
  , referenceVisitedGroups :: Set.Set Word64
  }

emptyPreparedReferenceWorklist :: PreparedReferenceWorklist
emptyPreparedReferenceWorklist = PreparedReferenceWorklist Map.empty Map.empty Map.empty Set.empty Set.empty

admitPreparedReferenceUnits :: [(PreparedModule,Map Word64 [ReferenceFact])]
  -> PreparedReferenceWorklist -> PreparedReferenceWorklist
admitPreparedReferenceUnits units initial = foldl' addUnit initial units
  where
    addUnit known (prepared,facts) = foldl' (addGroup facts) known (pmBindings prepared)
    addGroup facts known (binding,_) = case topBinders binding of
      [] -> known
      first:rest ->
        let key = getKey (varUnique first)
            tops = map varUnique (first:rest)
        -- Empty groups still contribute their definitions to reachability.
        -- No future root can make them emit an external reference.
        in case Map.lookup key facts of
          Just body@(_:_) -> known
            { referenceGroupOf = foldl' (\index top -> Map.insert top key index)
              (referenceGroupOf known) (map getKey tops)
            , referenceGroupTops = Map.insert key tops (referenceGroupTops known)
            , referenceGroupBodies = Map.insert key body (referenceGroupBodies known)
            , referenceNewGroups = Set.insert key (referenceNewGroups known) }
          _ -> known

-- The complete reached set is carried by the reachability owner. This frontier
-- retains no source or compiler authority and never supplies definitions.
-- Incremental units have immutable, disjoint group definitions. Replacing an
-- existing group's body requires a replacement advance and the complete current
-- unit selection, which retires this ledger before admitting the new facts.
discoverPreparedReferences :: ProjectionContext -> PreparedReachAdvance
  -> [(PreparedModule,Map Word64 [ReferenceFact])]
  -> PreparedReferenceWorklist -> ([Id],PreparedReferenceWorklist)
discoverPreparedReferences context advance units previous =
  let reach = preparedReachabilityAfter advance
      (changed, prior) = case preparedReachDelta advance of
        IncrementalReached fresh -> (fresh, previous)
        ReplacementReached fresh -> (fresh, emptyPreparedReferenceWorklist)
      known = admitPreparedReferenceUnits units prior
      groups = (Set.fromList [group | top <- changed
                 , Just group <- [Map.lookup (getKey top) (referenceGroupOf known)]]
          `Set.union` referenceNewGroups known) `Set.difference` referenceVisitedGroups known
      selected = Set.filter (\group -> any (`elementOfUniqSet` reachedUniques reach)
          (Map.findWithDefault [] group (referenceGroupTops known))) groups
      references = Map.elems (Map.fromList
        [(referenceSymbol fact,referenceBinder fact) | group <- Set.toAscList selected
        , fact <- Map.findWithDefault [] group (referenceGroupBodies known)
        , not (elementOfUniqSet (varUnique (referenceBinder fact)) (admittedTops reach))
        , Map.notMember (referenceSymbol fact) (projectionRetainedGenerations context)])
  in (references,known
      { referenceNewGroups=Set.empty
      , referenceVisitedGroups=referenceVisitedGroups known `Set.union` selected })

-- | Exact external value references of the selected top closure. The identity
-- map is always computed before filtering. Recovery uses Ids, never occurrence
-- strings or the imported-only annotations returned by stg2stg.
preparedTargetReferences :: ProjectionContext -> [PreparedModule] -> [Id]
preparedTargetReferences context modules =
  combinePreparedTargetReferences context defined keep
    [(prepared, preparedModuleReferenceFacts context prepared) | prepared <- modules]
  where
    (_, selected) = selectPreparedTarget context modules
    defined = mkUniqSet [varUnique binder | prepared <- modules
      , (binding, _) <- pmBindings prepared, binder <- topBinders binding]
    reachable = mkUniqSet [varUnique binder | prepared <- selected
      , (binding, _) <- pmBindings prepared, binder <- topBinders binding]
    keep binding = any ((`elementOfUniqSet` reachable) . varUnique) (topBinders binding)

-- | Per-module, round-invariant reachability input for recovery: every
-- individual top in binding order with the raw uniques its body mentions
-- (none for a top 'skippedFromRecovery' leaves unrecovered, as in
-- 'selectPreparedTarget').
preparedModuleReachFacts :: ProjectionContext -> PreparedModule -> [(Id, [Unique])]
preparedModuleReachFacts context = snd . preparedModuleRecoveryFacts context

-- | Tops of the home modules whose identity is the entry or an auxiliary
-- root. Recovered modules never share a home module's identity namespace, so
-- home spellings, and therefore these seeds, do not change as recovery adds
-- modules.
preparedSeedUniques :: ProjectionContext -> [PreparedModule] -> UniqSet Unique
preparedSeedUniques context home = mkUniqSet
  [ varUnique binder
  | prepared <- home
  , (binding, _) <- pmBindings prepared
  , binder <- topBinders binding
  , Just symbol <- [lookupVarEnv identities binder]
  , symbol == projectionEntry context || symbol `elem` projectionAuxiliaryRoots context
  ]
  where
    identities = buildTopIdentityMap home

-- Every admitted HOME roster is indexed before filtering. Keep each
-- component's own prepared body and typed-site arena with its definitions.
-- The reverse index allows several GHC uniques for one external identity.
data PreparedHomeIndex = PreparedHomeIndex
  { homeModulesInOrder :: [PreparedModule]
  , homeModuleDefinitions :: [(PreparedModule, UniqSet Unique)]
  , homeTopIdentities :: VarEnv SymbolIdentity
  , homeNameIdentities :: Map Name SymbolIdentity
  , homeSeedIndexes :: [Map SymbolIdentity (UniqSet Unique)]
  , homeStableSpellings :: Map Name Text
  , homeDefiningOwners :: Set Module
  }

-- Only the request-local pair owns a PreparedModule. Detached cache entries
-- must not retain the module's resolver or lazy references to its Ids.
data ModuleTops = ModuleTops
  !(VarEnv SymbolIdentity) !(Map Name SymbolIdentity) (UniqSet Unique)
  (Map SymbolIdentity (UniqSet Unique))

data IndexedOriginal = IndexedOriginal
  !PreparedModule !RawModuleProducts !(Set SymbolIdentity) !ModuleTops

indexedOriginalModule :: IndexedOriginal -> PreparedModule
indexedOriginalModule (IndexedOriginal prepared _ _ _) = prepared

indexedOriginalRaw :: IndexedOriginal -> RawModuleProducts
indexedOriginalRaw (IndexedOriginal _ raw _ _) = raw

indexedOriginalSymbols :: IndexedOriginal -> Set SymbolIdentity
indexedOriginalSymbols (IndexedOriginal _ _ symbols _) = symbols

forceHomeNames :: Map Name SymbolIdentity -> ()
forceHomeNames = Map.foldl' (\() -> forceSymbol) ()

forceSymbol :: SymbolIdentity -> ()
forceSymbol identity =
  symbolUnit identity `seq` symbolModule identity `seq` symbolNamespace identity `seq`
    symbolOccurrence identity `seq` maybe () (\parent -> parent `seq` ()) (symbolRecordParent identity)

detachModuleTops :: VarEnv SymbolIdentity -> Map Name SymbolIdentity -> ModuleTops
detachModuleTops identities names = ModuleTops identities names
  (mkUniqSet (map getUnique (Map.keys names))) (indexHomeSeeds names)

-- Both complete and selected HOME rosters have fixed private spellings.
-- Only compose when each indexed roster already owns its exact spellings.
assembleOriginalHomeIndex :: [IndexedOriginal] -> (PreparedHomeIndex, Int)
assembleOriginalHomeIndex rows
  | not (and (zipWith issued home byName))
      || Set.size namespaces /= length ordinary
      || any ((`Set.member` namespaces) . namespace) components
      || Map.size names /= sum (map Map.size byName) = (prepareHomeIndex home, 0)
  | otherwise = (PreparedHomeIndex home definitions identities names seeds spellings
      (Set.fromList (map pmModule home)), length home)
  where
    home = map indexedOriginalModule rows
    (components,ordinary) = partition (isJust . pmHomeUnit) home
    namespace prepared = let owner = pmModule prepared
      in (unitString (moduleUnit owner),moduleNameString (moduleName owner))
    namespaces = Set.fromList (map namespace ordinary)
    issued prepared = Map.isSubmapOfBy (\spelling identity -> spelling == symbolOccurrence identity)
      (pmStableTopSpellings prepared)
    spellings = Map.unions (map pmStableTopSpellings home)
    indexes = [index | IndexedOriginal _ _ _ index <- rows]
    byName = [entries | ModuleTops _ entries _ _ <- indexes]
    names = Map.unions byName
    definitions = [(prepared,us) | IndexedOriginal prepared _ _ (ModuleTops _ _ us _) <- rows]
    identities = foldl' plusUFM emptyVarEnv [ids | ModuleTops ids _ _ _ <- indexes]
    seeds = [table | ModuleTops _ _ _ table <- indexes]

-- Extend only the executable view. The issued native inventory and all of
-- its cached support indexes stay independent of the private driver's tops.
extendPrivateHomeIndex :: PreparedModule -> PreparedHomeIndex
  -> Either NativeInventoryError PreparedHomeIndex
extendPrivateHomeIndex driver index
  | Set.member (pmModule driver) (homeDefiningOwners index)
    || not (Map.disjoint (indexedHomeNames index) (indexedHomeNames local))
    || not (Map.disjoint (indexedHomeNames index) (homeStableSpellings local))
    || not (Map.disjoint (indexedHomeNames local) (homeStableSpellings index)) =
      Left (NativeInventoryBackingFailure "private driver overlaps an admitted HOME owner or binder")
  | otherwise = Right (PreparedHomeIndex
      (homeModulesInOrder local ++ homeModulesInOrder index)
      (homeModuleDefinitions local ++ homeModuleDefinitions index)
      (plusUFM (homeTopIdentities index) (homeTopIdentities local))
      (Map.union (indexedHomeNames local) (indexedHomeNames index))
      (homeSeedIndexes local ++ homeSeedIndexes index)
      (Map.union (homeStableSpellings local) (homeStableSpellings index))
      (Set.insert (pmModule driver) (homeDefiningOwners index)))
  where
    local = prepareHomeIndex [driver]

indexedHomeModules :: PreparedHomeIndex -> [PreparedModule]
indexedHomeModules = homeModulesInOrder

indexedHomeNames :: PreparedHomeIndex -> Map Name SymbolIdentity
indexedHomeNames = homeNameIdentities

prepareHomeIndex :: [PreparedModule] -> PreparedHomeIndex
prepareHomeIndex home = PreparedHomeIndex home definitions identities names [indexHomeSeeds names] spellings owners
  where
    spellings = Map.unions (map pmStableTopSpellings home)
    owners = Set.fromList (map pmModule home)
    identities = extendTopIdentityMap emptyVarEnv spellings home
    definitions = [(prepared,mkUniqSet [varUnique binder | (binding,_) <- pmBindings prepared
      , binder <- topBinders binding]) | prepared <- home]
    names = Map.fromList
      [(varName binder,symbol) | prepared <- home
        , (binding,_) <- pmBindings prepared, binder <- topBinders binding
        , Just symbol <- [lookupVarEnv identities binder]]

indexHomeSeeds :: Map Name SymbolIdentity -> Map SymbolIdentity (UniqSet Unique)
indexHomeSeeds names = Map.fromListWith unionUniqSets
  [(symbol,mkUniqSet [getUnique name]) | (name,symbol) <- Map.toList names]

-- Local spellings collide only within a defining owner. The ordinary
-- component path adds disjoint owners. If an owner or a stable spelling
-- overlaps the census, assign again over the whole ordered closure.
extendHomeIdentities :: PreparedHomeIndex -> [PreparedModule] -> VarEnv SymbolIdentity
extendHomeIdentities index [] = homeTopIdentities index
extendHomeIdentities index additions
  | any ((`Set.member` homeDefiningOwners index) . pmModule) additions
      || not (Map.disjoint (indexedHomeNames index) incomingSpellings) =
      buildTopIdentityMap (home ++ additions)
  | otherwise = extendTopIdentityMap (homeTopIdentities index)
      (Map.union (homeStableSpellings index) incomingSpellings) additions
  where
    home = indexedHomeModules index
    incomingSpellings = Map.unions (map pmStableTopSpellings additions)

indexedPreparedSeedUniques :: ProjectionContext -> PreparedHomeIndex -> UniqSet Unique
indexedPreparedSeedUniques context =
  indexedHomeUniques (projectionEntry context : projectionAuxiliaryRoots context)

indexedHomeUniques :: [SymbolIdentity] -> PreparedHomeIndex -> UniqSet Unique
indexedHomeUniques roots index = foldl' unionUniqSets emptyUniqSet
  [ uniques | root <- roots
  , seeds <- homeSeedIndexes index, Just uniques <- [Map.lookup root seeds]
  ]

-- | 'selectPreparedTarget''s reachable closure over top uniques instead of
-- assigned identities (tops and identities correspond one to one within a
-- closure), carried across recovery's rounds instead of rebuilt by each one.
--
-- A round only ADMITS binding groups: it adds a defining module, or replaces
-- one with a preparation of a strictly larger exact body set that still names
-- every top its interface named. The dependency relation and its closure are
-- therefore monotone, and a round can cost what it admits rather than what the
-- closure already holds.
--
-- Two fields deliberately hold more than their name promises, because nothing
-- a caller asks can tell the difference:
--
-- * 'reachedUniques' is the RAW closure, so it also holds references that are
--   not tops of any admitted module. A reference that is not a top carries no
--   dependencies, so it never extends the walk, and its unique can never equal
--   a live top binder's. Pre-filtering every reference list against the tops
--   instead would cost one membership test per reference of every top,
--   reachable or not, in every round.
-- * 'admittedTops' keeps the tops of a replaced preparation. Only that
--   preparation's own bindings could name its preparation-local tops, and
--   those bindings are exactly what the replacement dropped; an external
--   reference names the interface Id, whose unique the replacement preserves.
data PreparedReachability = PreparedReachability
  { admittedTops :: !(UniqSet Unique)
  , reachedUniques :: !(UniqSet Unique)
  , topDependencies :: !(UniqFM Unique [Unique])
  }

emptyPreparedReachability :: PreparedReachability
emptyPreparedReachability =
  PreparedReachability emptyUniqSet emptyUniqSet emptyUFM

-- Detach only package facts from a settled graph. Raw reach includes bare
-- references: retain those belonging to reached package tops even when the
-- old consumer also reached them directly. A difference of visited sets
-- would lose them when the next consumer has different HOME edges.
closedPackageReach :: PreparedReachability -> [Unique] -> PreparedReachability -> PreparedReachability
closedPackageReach home roots settled = PreparedReachability definitions reached dependencies
  where
    definitions = admittedTops settled `minusUniqSet` admittedTops home
    dependencies = topDependencies settled `minusUFM` topDependencies home
    active = reachedUniques settled `intersectUniqSets` definitions
    reached = foldl' addUses (addListToUniqSet active roots) (nonDetEltsUniqSet active)
    addUses known top = addListToUniqSet known (fromMaybe [] (lookupUFM dependencies top))

-- The recovery owner checks identical package inputs and no edge back to
-- HOME before attaching. Both halves are then closed at their common roots.
attachPackageReach :: PreparedReachability -> PreparedReachability -> PreparedReachability
attachPackageReach current packages = PreparedReachability
  (admittedTops current `unionUniqSets` admittedTops packages)
  (reachedUniques current `unionUniqSets` reachedUniques packages)
  (topDependencies current `plusUFM` topDependencies packages)

-- | Admit the reach facts of newly prepared modules and re-close from @seeds@
-- and from every admitted top the walk had already reached. Re-expanding those
-- is what makes the incremental closure equal the whole-closure one: a top
-- reached as a bare reference before its defining module arrived, and a top
-- whose dependencies a re-preparation just replaced, both have dependencies
-- the previous round could not follow.
admitReachFacts :: [Unique] -> [[(Id, [Unique])]] -> PreparedReachability
  -> PreparedReachability
admitReachFacts seeds admitted carried = preparedReachabilityAfter
  (advanceReachFacts IncrementalReached seeds admitted carried)

-- Construction completes the graph update and issues exactly its newly visited
-- uniques. Consumers need no traversal of the complete sets to force the work.
-- Replacement starts from an empty closure and retires the reference ledger;
-- incremental admission retains previously visited groups and bare references.
data PreparedReachDelta
  = IncrementalReached ![Unique]
  | ReplacementReached ![Unique]

data PreparedReachAdvance = PreparedReachAdvance
  { advancedReachability :: !PreparedReachability
  , preparedReachDelta :: !PreparedReachDelta
  }

preparedReachabilityAfter :: PreparedReachAdvance -> PreparedReachability
preparedReachabilityAfter = advancedReachability

advanceReachFacts :: ([Unique] -> PreparedReachDelta) -> [Unique]
  -> [[(Id, [Unique])]] -> PreparedReachability -> PreparedReachAdvance
advanceReachFacts delta seeds admitted carried = PreparedReachAdvance reach (delta fresh)
  where
    (reached, fresh) = close (reachedUniques carried) [] (seeds ++ concatMap reexpanded entries)
    reach = PreparedReachability
      { admittedTops = addListToUniqSet (admittedTops carried) (map fst entries)
      , reachedUniques = reached
      , topDependencies = dependencies
      }
    entries = [ (varUnique binder, references)
              | facts <- admitted, (binder, references) <- facts ]
    dependencies = foldl' (\deps (unique, references) -> addToUFM deps unique references)
      (topDependencies carried) entries
    reexpanded (unique, references)
      | unique `elementOfUniqSet` reachedUniques carried = references
      | otherwise = []
    close !visited !freshUniques [] = (visited, freshUniques)
    close !visited !freshUniques (unique : pending)
      | unique `elementOfUniqSet` visited = close visited freshUniques pending
      | otherwise = close (addOneToUniqSet visited unique) (unique:freshUniques)
          (fromMaybe [] (lookupUFM dependencies unique) <> pending)

-- Immutable unit additions retain prior facts. Replacing an actual unit
-- variant closes from roots against the current complete facts.
data PreparedReachUpdate
  = AdmitPreparedFacts [[(Id,[Unique])]]
  | ReplacePreparedFacts [[(Id,[Unique])]]

updatePreparedReachability :: [Unique] -> PreparedReachUpdate -> PreparedReachability -> PreparedReachAdvance
updatePreparedReachability seeds update carried = case update of
  AdmitPreparedFacts additions -> advanceReachFacts IncrementalReached seeds additions carried
  ReplacePreparedFacts current -> advanceReachFacts ReplacementReached seeds current emptyPreparedReachability

-- | Retention is looked up by external identity only (namespace "value"),
-- never inferred from module membership: a symbol present in the caller's
-- retained-generation map is an executable import regardless of whether its
-- defining module happens to be compiled alongside the referencing program.
retainedGenerationOf :: ProjectionContext -> Id -> Maybe Word64
retainedGenerationOf context binder =
  Map.lookup (idSymbol "value" binder) (projectionRetainedGenerations context)

skippedFromRecovery :: ProjectionContext -> Id -> Bool
skippedFromRecovery context binder =
  Map.member (varName binder) (projectionCurrentOriginals context)
    || isJust (retainedGenerationOf context binder) || registeredReplacement context binder

formattingSpec :: ProjectionContext -> Id -> Either ProjectionError (Maybe FormattingSpec)
formattingSpec context binder = case projectionFormattingAuthority context of
  Nothing -> Right Nothing
  Just authority -> case classifyFormatting authority binder of
    Left failure -> Left (UnsupportedPreparedShape (Text.pack (show failure)))
    Right spec -> Right spec

registeredFormatting :: ProjectionContext -> Id -> Bool
registeredFormatting context binder = case formattingSpec context binder of
  Right (Just _) -> True
  _ -> False

timeSpec :: ProjectionContext -> Id -> Either ProjectionError (Maybe TimeSpec)
timeSpec context binder = case projectionTimeAuthority context of
  Nothing -> Right Nothing
  Just authority -> case classifyTime authority binder of
    Left failure -> Left (UnsupportedPreparedShape (Text.pack (show failure)))
    Right spec -> Right spec

registeredTime :: ProjectionContext -> Id -> Bool
registeredTime context binder = case timeSpec context binder of
  Right (Just _) -> True
  _ -> False

jsonSpec :: ProjectionContext -> Id -> Either ProjectionError (Maybe JsonSpec)
jsonSpec context binder = case projectionJsonAuthority context of
  Nothing -> Right Nothing
  Just authority -> case classifyJson authority binder of
    Left failure -> Left (UnsupportedPreparedShape (Text.pack (show failure)))
    Right spec -> Right spec

registeredJson :: ProjectionContext -> Id -> Bool
registeredJson context binder = case jsonSpec context binder of
  Right (Just _) -> True
  _ -> False

registeredReplacement :: ProjectionContext -> Id -> Bool
registeredReplacement context binder =
  registeredFormatting context binder || registeredTime context binder
    || registeredJson context binder
    || isJust (deferredFunction binder)

selectPreparedTarget :: ProjectionContext -> [PreparedModule]
  -> (VarEnv SymbolIdentity, [PreparedModule])
selectPreparedTarget context modules =
  (topIdentityMap, [ filterPreparedBindings isReachable prepared
    | prepared <- modules
    , any isReachable (pmBindings prepared)
    ])
  where
    topIdentityMap = buildTopIdentityMap modules
    topUniqueIdentityMap = buildTopUniqueIdentityMap topIdentityMap modules
    allBindings =
      [ (pmModule prepared, binding)
      | prepared <- modules
      , (binding, _) <- pmBindings prepared
      ]
    topLevel = mkUniqSet
      [ varUnique binder
      | (_, binding) <- allBindings
      , binder <- topBinders binding
      ]
    entry = projectionEntry context
    auxiliaryRoots = projectionAuxiliaryRoots context
    seedSymbols =
      [ symbol
      | (_, binding) <- allBindings
      , binder <- topBinders binding
      , let symbol = mappedTopIdentity binder
      , symbol == entry || symbol `elem` auxiliaryRoots
      ]
    -- A top whose body is never recovered -- a registered replacement or a
    -- retained-generation import -- is a closure boundary: its own
    -- references must not make its floated sub-bindings reachable. The same
    -- 'skippedFromRecovery' predicate governs 'preparedModuleRecoveryFacts', so
    -- reachability and recovery cannot disagree about which bodies exist.
    dependencies = Map.fromListWith (<>)
      [ (mappedTopIdentity binder, Set.fromList
          [ symbol
          | unique <- if skippedFromRecovery context binder then [] else
              nonDetEltsUniqSet (topBindingReferences modul topLevel single)
          , Just symbol <- [lookupUFM topUniqueIdentityMap unique]
          ])
      | (modul, binding) <- allBindings
      , (binder, single) <- individualTops binding
      ]
    reachableSymbols = close Set.empty seedSymbols
    isReachable (binding, _) = any
      (\binder -> mappedTopIdentity binder `Set.member` reachableSymbols)
      (topBinders binding)
    close :: Set SymbolIdentity -> [SymbolIdentity] -> Set SymbolIdentity
    close visited [] = visited
    close visited (symbol : pending)
      | symbol `Set.member` visited = close visited pending
      | otherwise = close (Set.insert symbol visited)
          (maybe pending (\next -> Set.toList next <> pending)
            (Map.lookup symbol dependencies))

    mappedTopIdentity binder = lookupVarEnv topIdentityMap binder
      `orElse` idSymbol (topIdentityNamespace binder) binder

    orElse (Just value) _ = value
    orElse Nothing fallback = fallback

topBinders :: CgStgTopBinding -> [Id]
topBinders (StgTopStringLit binder _) = [binder]
topBinders (StgTopLifted binding) = bindingBinders binding

-- | Drop a module's own definitions of its retained-generation imports. A
-- group is dropped only when every one of its binders is retained, so an
-- ordinary sibling recursive with a retained import still gets a body.
-- References to the dropped binder still resolve (as a 'Global'):
-- 'topSymbols'/'homeModules' are built from the unfiltered module list
-- upstream of this filter, never from this one.
dropRetainedTops :: ProjectionContext -> PreparedModule -> PreparedModule
dropRetainedTops context = filterPreparedBindings (keepPreparedTop context . fst)

keepPreparedTop :: ProjectionContext -> CgStgTopBinding -> Bool
keepPreparedTop context binding =
  not (all (\binder -> Map.member (varName binder) (projectionCurrentOriginals context)
    || isJust (retainedGenerationOf context binder)) (topBinders binding))

-- | Assign stable identities to internal tops before any target reachability
-- filtering.  Internal names may repeat (and a generated suffix may already
-- be an authored spelling), so reserve every original spelling first and claim
-- either that spelling or the first unused suffix in emission order. The
-- allocation is local to a symbol namespace; external names are retained
-- byte-for-byte while constraining generated suffixes around them. Canonical
-- preparation also issues reserved internal spellings from its complete owner
-- census; those remain fixed as independently prepared components accumulate.
buildTopIdentityMap :: [PreparedModule] -> VarEnv SymbolIdentity
buildTopIdentityMap modules =
  extendTopIdentityMap emptyVarEnv (Map.unions (map pmStableTopSpellings modules)) modules

extendTopIdentityMap :: VarEnv SymbolIdentity -> Map Name Text -> [PreparedModule] -> VarEnv SymbolIdentity
extendTopIdentityMap initial stableSpellings modules = foldl' insert initial (zip binders assigned)
  where
    binders =
      [ (pmModule prepared, binder)
      | prepared <- modules
      , (binding, _) <- pmBindings prepared
      , binder <- topBinders binding
      ]
    fixed binder = isExternalName (varName binder)
      || Map.member (varName binder) stableSpellings
    raw (fallback, binder) =
      let symbol = idSymbolFor fallback (topIdentityNamespace binder) binder
      in if isExternalName (varName binder) then symbol else
        maybe symbol (\spelling -> symbol {symbolOccurrence = spelling})
          (Map.lookup (varName binder) stableSpellings)
    symbols = map raw binders
    assigned = assignTopIdentitySpellings
      (zip symbols (map (fixed . snd) binders))
    insert mappings ((_, binder), symbol) = extendVarEnv mappings binder symbol

buildTopUniqueIdentityMap :: VarEnv SymbolIdentity -> [PreparedModule]
  -> UniqFM Unique SymbolIdentity
buildTopUniqueIdentityMap topIdentityMap modules = listToUFM
  [ (varUnique binder, symbol)
  | prepared <- modules
  , (binding, _) <- pmBindings prepared
  , binder <- topBinders binding
  , Just symbol <- [lookupVarEnv topIdentityMap binder]
  ]

-- | Deterministic identity allocation shared by projection and collision
-- regressions. The Bool marks a fixed spelling (external or preparation-issued),
-- retained exactly; all original spellings reserve suffixes for other internal tops.
assignTopIdentitySpellings
  :: [(SymbolIdentity, Bool)] -> [SymbolIdentity]
assignTopIdentitySpellings entries = reverse (snd (foldl' allocateOne
  (externalClaims, []) entries))
  where
    -- The accumulator holds assigned spellings newest first; recovery calls
    -- this once per round over the whole closure, so an append per entry
    -- made each call quadratic in the number of tops.
    reserved :: Map (Text, Text, Text) (Set Text)
    reserved = Map.fromListWith Set.union
      [ (namespaceKey symbol, Set.singleton (symbolOccurrence symbol))
      | (symbol, _) <- entries
      ]
    externalClaims :: Map (Text, Text, Text) (Set Text)
    externalClaims = Map.fromListWith Set.union
      [ (namespaceKey symbol, Set.singleton (symbolOccurrence symbol))
      | (symbol, external) <- entries
      , external
      ]
    allocateOne (claimedByNamespace, assigned) (symbol, external)
      | external = (claimedByNamespace, symbol : assigned)
      | otherwise =
          let key = namespaceKey symbol
              claimed = Map.findWithDefault Set.empty key claimedByNamespace
              reservedNames = Map.findWithDefault Set.empty key reserved
              occurrence = chooseOccurrence (symbolOccurrence symbol)
                claimed reservedNames
              nextClaimed = Set.insert occurrence claimed
          in (Map.insert key nextClaimed claimedByNamespace,
              symbol { symbolOccurrence = occurrence } : assigned)

    chooseOccurrence :: Text -> Set Text -> Set Text -> Text
    chooseOccurrence original claimed reservedNames
      | original `Set.notMember` claimed = original
      | otherwise = case listToMaybe
          [ candidate | n <- [1 :: Int ..]
          , let candidate = original <> "." <> Text.pack (show n)
          , candidate `Set.notMember` blocked
          ] of
          Just value -> value
          Nothing -> original
      where
        blocked = claimed `Set.union` reservedNames

    namespaceKey symbol =
      (symbolUnit symbol, symbolModule symbol, symbolNamespace symbol)

preallocate :: [PreparedModule] -> P ()
preallocate modules = do
  mapM_ (mapM_ (registerBindingArities . fst) . pmBindings) modules
  mapM_ (mapM_ allocateTop . pmBindings) modules
  where
    allocateTop (StgTopStringLit binder _, _) = allocateTopValue binder >> pure ()
    allocateTop (StgTopLifted binding, _) = mapM_ allocateTopValue (bindingBinders binding) >> pure ()

projectModule :: PreparedModule -> P [Group TopBinding]
projectModule prepared = withIdentityResolver (pmIdentityResolver prepared) $
  mapM (projectTop prepared . fst) (pmBindings prepared)

-- One module projection owns this immutable index. Its graph stays lazy so
-- groups without typed sites do not force an otherwise unused full graph.
data PreparedEvidenceIndex = PreparedEvidenceIndex
  { evidenceIdentityResolver :: IdentityResolver
  , evidenceGraph :: TypePolicy.TypeGraph
  , evidenceSitesByOwner :: Map Word64 [(Int, PreparedSite)]
  , evidenceRejectionsByOwner :: Map Word64 [(Int, SiteRejection)]
  }

-- A plan is issued once for this prepared allocation and projection context.
-- Its node cells are lazy: selecting no sites must not inspect the module graph,
-- and an unselected node must not validate physical declarations or identities.
-- Node indexes and constructor slots identify occurrences only inside this plan;
-- nominal GHC identity never authorizes reuse of another physical declaration.
newtype ModuleEvidencePlan = ModuleEvidencePlan (IntMap.IntMap EvidenceNodeRecipe)

type CheckedConstructor = (IssuedConstructor, ConstructorDecl)
type SymbolicEvidenceNode = TypeNodeF CheckedConstructor TypeIdentity RuntimeRep

data EvidenceNodeRecipe = EvidenceNodeRecipe
  { recipeConstructors :: [Either ProjectionError CheckedConstructor]
  , recipeNode :: Either ProjectionError SymbolicEvidenceNode
  , recipeTemplate :: Either ProjectionError [RuntimeRep]
  , recipeEdges :: [(TypeEdgeRoleF GHC.PrimRep, TypeNodeId,
      Either ProjectionError (TypeEdgeRoleF RuntimeRep))]
  }

buildModuleEvidencePlan :: PState -> PreparedModule -> ModuleEvidencePlan
buildModuleEvidencePlan initial prepared = ModuleEvidencePlan
  (LazyIntMap.mapWithKey build (TypePolicy.tgNodes graph))
 where
  graph = pmTypeGraph prepared
  run :: P a -> Either ProjectionError a
  run action = evalStateT action initial
  build index node = recipe
   where
    checked = map (run . constructorDeclaration) (constructorsForEvidenceNode node)
    recipe = EvidenceNodeRecipe checked
      (run (lowerEvidenceNode (\_ -> case checked of
        [declaration] -> lift declaration
        _ -> failShape "planned constructor template has invalid occurrence count") node))
      (case node of
        TypeConstructorTemplate constructor -> run
          (checkEvidenceTemplate graph (TypeNodeId (fromIntegral index)) constructor)
        _ -> Left (UnsupportedPreparedShape "finite type declaration names a non-constructor template"))
      [(role, target, run (lowerEvidenceRole role)) | (role, target) <- graphOutgoing graph index]

lookupEvidenceRecipe :: ModuleEvidencePlan -> Int -> Either ProjectionError EvidenceNodeRecipe
lookupEvidenceRecipe (ModuleEvidencePlan nodes) index = maybe
  (Left (UnsupportedPreparedShape "selected evidence node has no module plan occurrence")) Right
  (LazyIntMap.lookup index nodes)

-- Replay publication in each group's original order. The plan shares physical
-- facts, never local IDs, conflict decisions, arenas or rollback state.
validatePlannedConstructorEvidence :: ModuleEvidencePlan -> SelectedTypeGraph -> P ()
validatePlannedConstructorEvidence plan (SelectedTypeGraph _ nodes) =
  forM_ nodes $ \(index,_) -> do
    recipe <- lift (lookupEvidenceRecipe plan index)
    validateConstructorActions
      [lift checked >>= internCheckedConstructor | checked <- recipeConstructors recipe]

instantiateEvidenceNode :: ModuleEvidencePlan -> Int -> TypeNodeF DataCon GHC.TyCon GHC.PrimRep
  -> P TypeNode
instantiateEvidenceNode plan index rewritten = do
  recipe <- lift (lookupEvidenceRecipe plan index)
  symbolic <- lift (recipeNode recipe)
  case symbolic of
    TypeConstructorTemplate checked -> TypeConstructorTemplate <$> internCheckedConstructor checked
    TypeDeclaration identity flags form restriction -> pure (TypeDeclaration identity flags
      (case rewritten of
        TypeDeclaration _ _ (OpaqueDeclaration kind reason) _ -> OpaqueDeclaration kind reason
        _ -> form) restriction)
    TypeRoot domain flags rendered -> pure (TypeRoot domain flags rendered)
    TypeBound bound -> pure (TypeBound bound)
    TypeNominalApplication -> pure TypeNominalApplication
    TypeApplication -> pure TypeApplication
    TypeFunction flag -> pure (TypeFunction flag)
    TypeForAll flag -> pure (TypeForAll flag)
    TypeLiteral literal -> pure (TypeLiteral literal)

data SelectedPreparedEvidence = SelectedPreparedEvidence
  { selectedIdentityResolver :: IdentityResolver
  , selectedEvidenceGraph :: SelectedTypeGraph
  , selectedEvidenceSites :: [PreparedSite]
  , selectedEvidencePlan :: Maybe ModuleEvidencePlan
  }

indexPreparedEvidence :: PreparedModule -> PreparedEvidenceIndex
indexPreparedEvidence prepared = PreparedEvidenceIndex
  { evidenceIdentityResolver = pmIdentityResolver prepared
  , evidenceGraph = pmTypeGraph prepared
  , evidenceSitesByOwner = Map.fromListWith (<>)
      [ (owner, [(ordinal, site)])
      | (ordinal, site) <- zip [0 :: Int ..] (pmPreparedSites prepared)
      , owner <- Set.toList (ownedTops (psOwner site)) ]
  , evidenceRejectionsByOwner = Map.fromListWith (<>)
      [ (getKey (varUnique (srBinder rejection)), [(ordinal, rejection)])
      | (ordinal, rejection) <- zip [0 :: Int ..] (pmSiteRejections prepared) ]
  }
 where
  -- CorePrep/STG can float a site's computation into a separate original
  -- top. The exact source owner's introduced-top dependency closure owns its site
  -- evidence too: a captured floated closure must not depend on the source
  -- owner's native image remaining code-reachable. No scalar literal or
  -- rendered binder spelling is used to recover this relationship. Exact
  -- pre-CorePrep top Names keep authored helpers independent even when they
  -- have internal linkage; recursive peers remain indivisible.
  bindings = map fst (pmBindings prepared)
  introducedTops = mkUniqSet [varUnique binder | binding <- bindings, binder <- topBinders binding
    , varName binder `Set.notMember` pmOriginalTopNames prepared]
  dependencies = Map.fromList
    [ (getKey (varUnique binder), Set.fromList (map getKey (nonDetEltsUniqSet
        (topBindingReferences (pmModule prepared) introducedTops binding)))
        `Set.union` Set.fromList (map (getKey . varUnique) (topBinders binding)))
    | binding <- bindings, binder <- topBinders binding ]
  ownedTops binder = Map.findWithDefault Set.empty (getKey (varUnique binder)) closures
  closures = Map.fromSet (\owner -> go [owner] Set.empty) (Set.fromList
    (map (getKey . varUnique . psOwner) (pmPreparedSites prepared)))
  go [] visited = visited
  go (owner:pending) visited
    | owner `Set.member` visited = go pending visited
    | otherwise = go (Set.toList (Map.findWithDefault Set.empty owner dependencies) ++ pending)
        (Set.insert owner visited)

selectPreparedEvidence :: PreparedEvidenceIndex -> [Id]
  -> Either ProjectionError SelectedPreparedEvidence
selectPreparedEvidence index binders = do
  let sites = selectOwnedEvidence binders (evidenceSitesByOwner index)
      roots = concat [ psWireNode site : psInputNodes site | site <- sites ]
  graph <- selectTypeGraph (evidenceGraph index) roots
  pure (SelectedPreparedEvidence (evidenceIdentityResolver index) graph sites Nothing)

-- Original ordinals recover module row order even for recursive groups whose
-- binders are encountered in a different order.
selectOwnedEvidence :: [Id] -> Map Word64 [(Int, a)] -> [a]
selectOwnedEvidence binders rowsByOwner = IntMap.elems (IntMap.fromList
  [ row
  | owner <- Set.toList (Set.fromList (map (getKey . varUnique) binders))
  , row <- Map.findWithDefault [] owner rowsByOwner ])

preparedEvidence :: PreparedModule -> Either ProjectionError SelectedPreparedEvidence
preparedEvidence prepared = selectPreparedEvidence (indexPreparedEvidence prepared)
  [ binder | (binding, _) <- pmBindings prepared, binder <- topBinders binding ]

-- | Lower only evidence owned by the executable tops retained in each module.
-- Graph ids are module-local during elaboration; this pass compacts reachable
-- nodes in module/original order and rebases every edge into one program table.
-- An admitted auxiliary root's own result type follows the module evidence
-- ('lowerAuxiliaryRootEvidence'); intrinsic constructor reply graphs follow.
-- A recipe retains the exact GHC constructor object that produced its finite
-- graph. The nominal key only narrows the search; a hit requires that same
-- physical object. Each selected group still lowers into its own arena with
-- its own resolver, carriers, constructor conflicts and local IDs.
data ReplyRecipe = ReplyRecipe DataCon TypePolicy.TypeGraph TypeNodeId

-- The cache lives only for one selected module traversal. It grows only from
-- successful groups and retains at most one recipe per visited physical
-- constructor object; it is discarded with that traversal.
newtype ReplyRecipeCache = ReplyRecipeCache
  { replyRecipes :: Map ConstructorIdentity [ReplyRecipe] }

emptyReplyRecipeCache :: ReplyRecipeCache
emptyReplyRecipeCache = ReplyRecipeCache Map.empty

lookupReplyRecipe :: IssuedConstructor -> ReplyRecipeCache
  -> Maybe (TypePolicy.TypeGraph, TypeNodeId)
lookupReplyRecipe issued cache = listToMaybe
  [ (graph, root)
  | ReplyRecipe source graph root <- Map.findWithDefault []
      (issuedConstructorIdentity issued) (replyRecipes cache)
  , samePhysicalConstructor source (issuedDataCon issued) ]

-- A true result proves the two retained GHC values are the same heap object.
-- False merely misses the optimization; neither GHC's nominal Eq nor Unique
-- can authorize graph reuse across physical declaration alternatives.
samePhysicalConstructor :: DataCon -> DataCon -> Bool
samePhysicalConstructor first second = first `seq` second `seq`
  isTrue# (reallyUnsafePtrEquality# first second)

retainReplyRecipe :: IssuedConstructor -> TypePolicy.TypeGraph -> TypeNodeId
  -> ReplyRecipeCache -> ReplyRecipeCache
retainReplyRecipe issued graph root cache = cache
  { replyRecipes = Map.insertWith (++) (issuedConstructorIdentity issued)
      [ReplyRecipe (issuedDataCon issued) graph root] (replyRecipes cache) }

lowerPreparedEvidence :: ReplyRecipeCache -> [PreparedModule] -> [SelectedPreparedEvidence]
  -> [AuxiliaryRootEvidence]
  -> P (TypeGraph, [SiteRow], [(ConstructorId, ConstructorReply)], ReplyRecipeCache, ReplyWork)
lowerPreparedEvidence recipes modules evidence auxiliary = do
  (moduleNodes, moduleSites) <- foldM lowerOne (emptyProjectedTypeGraph, []) evidence
  auxNodes <- lowerAuxiliaryRootEvidence auxiliary (graphNodeCount moduleNodes)
  carriers <- fmap concat $ forM modules $ \prepared -> withIdentityResolver (pmIdentityResolver prepared) $
    traverse resolveProjectedTypeIdentity (maybe [] pure (pmRequestSiteTyCon prepared))
  (verbNodes, verbSites, nextRecipes, replyWork) <-
    lowerConstructorReplies recipes (Set.fromList carriers)
      (graphNodeCount moduleNodes + graphNodeCount auxNodes)
  let sites = moduleSites
      duplicates = Map.keys (Map.filter (> (1 :: Int))
        (Map.fromListWith (+) [(siteId site, 1) | site <- sites]))
  case duplicates of
    duplicate : _ -> failShape
      ("duplicate selected prepared site id " <> Text.pack (show duplicate))
    [] -> do
      let combined = unionTypeGraphs (unionTypeGraphs moduleNodes auxNodes) verbNodes
      (graph, rebase) <- lift (assembleTypeGraph combined)
      sites' <- traverse (\site -> do
        wire <- lift (rebase (siteWire site))
        inputs <- traverse (lift . rebase) (siteInputs site)
        pure site { siteWire = wire, siteInputs = inputs }) sites
      replies <- traverse (\(constructor, reply) -> (constructor,) <$> case reply of
        StaticReply root -> StaticReply <$> lift (rebase root)
        ReplyAtSite -> pure ReplyAtSite
        StaticReplyWithSite root field payload capture ->
          (\root' -> StaticReplyWithSite root' field payload capture) <$> lift (rebase root)) verbSites
      checkedReplies <- foldM (\known (constructor,reply) -> case Map.lookup constructor known of
        Just prior | prior /= reply -> failShape "one constructor identity has conflicting reply graphs"
        _ -> pure (Map.insert constructor reply known)) Map.empty replies
      pure (graph, sites', Map.toAscList checkedReplies, nextRecipes, replyWork)
 where
  lowerOne (priorNodes, priorSites) selectedEvidence = withIdentityResolver (selectedIdentityResolver selectedEvidence) $ do
    let selected = selectedEvidenceSites selectedEvidence
    (lowered, rebase) <- lowerSelectedTypeGraphWithPlan (selectedEvidencePlan selectedEvidence)
      (graphNodeCount priorNodes) (selectedEvidenceGraph selectedEvidence)
    rows <- traverse (\site -> do
          wire <- rebase (psWireNode site)
          inputs <- traverse rebase (psInputNodes site)
          pure SiteRow
              { siteId = Effect.ysSite (psSite site)
              , siteOrigin = Effect.ysOrigin (psSite site)
              , siteOrdinal = Effect.ysOrdinal (psSite site)
              , siteDelivery = lowerDelivery (psDelivery site)
              , siteWire = wire
              , siteInputs = inputs
              }) selected
    pure (unionTypeGraphs priorNodes lowered, priorSites <> rows)

-- The captured resolver stays paired with the validated auxiliary graph through
-- subsequent lowering. Only the early validator issues this private evidence.
data AuxiliaryRootEvidence = AuxiliaryRootEvidence IdentityResolver
  TypePolicy.TypeGraph [TypePolicy.TypeNodeId]

-- Compare all reachable constructor evidence before projecting bindings or
-- lowering any one graph. Representation recovery may roll one graph's local
-- state back; a conflict in that graph must still reject the complete program
-- in either encounter order. Publication remains owned by 'internConstructor'.
validatePreparedEvidence :: ProjectionContext -> [PreparedModule]
  -> [SelectedPreparedEvidence] -> [DataCon] -> P [AuxiliaryRootEvidence]
validatePreparedEvidence context modules evidence hostConstructors = do
  forM_ evidence $ \selected -> withIdentityResolver (selectedIdentityResolver selected) $
    case selectedEvidencePlan selected of
      Nothing -> validateConstructorEvidence (constructorsForSelectedTypeGraph (selectedEvidenceGraph selected))
      Just plan -> validatePlannedConstructorEvidence plan (selectedEvidenceGraph selected)
  auxiliary <- forM modules $ \prepared -> withIdentityResolver (pmIdentityResolver prepared) $ do
    (auxiliaryNodes, auxiliaryRoots) <- auxiliaryRootTypeGraph context prepared
    auxiliaryEvidence <- lift (constructorsForTypeGraph auxiliaryNodes auxiliaryRoots)
    validateConstructorEvidence auxiliaryEvidence
    pure (AuxiliaryRootEvidence (pmIdentityResolver prepared) auxiliaryNodes auxiliaryRoots)
  validateConstructorEvidence hostConstructors
  pure auxiliary

-- | Force-intern type evidence for every admitted auxiliary root's own
-- answer type, the same way a declared site's answer type is interned
-- ('lowerOne'/'siteWireType' in "Tidepool.PreparedSites"). An auxiliary root
-- is not itself a site: nothing about ordinary site traversal reaches its
-- answer type, so a program whose turns never independently construct or
-- observe that type (no 'httpGet', no rendered 'Left'/'Right') would
-- otherwise leave its constructors out of the program's evidence even though
-- the auxiliary root itself needs to read them back.
--
-- The answer type is read off the binder's own pre-erasure GHC 'Type' via
-- 'splitFunTys', never off its STG closure result type: an eta-unexpanded
-- zero-arity root can retain the whole function arrow there.
--
-- An auxiliary root's answer type is skipped for evidence interning when
-- it still carries a free type variable after stripping leading foralls and
-- function arguments (a genuinely
-- polymorphic root like 'Tidepool.Session.preparedApplyEntryTargetName'/
-- 'Tidepool.Session.preparedApplyValueTargetName', whose settled result is
-- whatever the applied closure returns, not one concrete turn's type).
-- 'TypePolicy.internType'/'classifyType' has no node for an unresolved type
-- variable, so interning one would fail the whole projection rather than
-- leaving the root's own evidence merely absent. Concrete auxiliary roots
-- are unaffected by this filter.
lowerAuxiliaryRootEvidence :: [AuxiliaryRootEvidence] -> Int -> P TypeGraph
lowerAuxiliaryRootEvidence auxiliary base = foldM lowerOne emptyProjectedTypeGraph auxiliary
 where
  lowerOne prior (AuxiliaryRootEvidence resolver nodes graphRoots) = withIdentityResolver resolver $ do
    (lowered, _rebase) <- lowerTypeGraph (base + graphNodeCount prior) nodes graphRoots
    pure (unionTypeGraphs prior lowered)

auxiliaryRootTypeGraph :: ProjectionContext -> PreparedModule
  -> P (TypePolicy.TypeGraph, [TypePolicy.TypeNodeId])
auxiliaryRootTypeGraph context prepared = do
  let roots = Set.fromList (projectionAuxiliaryRoots context)
  topSymbolMap <- gets topSymbols
  let answerTypes =
        [ answerType
        | (binding, _) <- pmBindings prepared
        , binder <- topBinders binding
        , Just symbol <- [lookupVarEnv topSymbolMap binder]
        , symbol `Set.member` roots
        , let answerType = snd (splitFunTys (snd (splitForAllTyCoVars (varType binder))))
        , isEmptyVarSet (tyCoVarsOfType answerType)
        ]
  (graphRoots, builder) <- lift $ either (Left . TypeEvidenceIssuanceFailure) Right
    (runStateT (traverse TypePolicy.internType answerTypes) TypePolicy.emptyTypeGraphBuilder)
  graph <- lift $ either (Left . TypeEvidenceIssuanceFailure) Right (TypePolicy.finishTypeGraph builder)
  pure (graph, graphRoots)

-- | A genuine saturated GHC constructor owns its result graph independently
-- of effect rows. Only the exact compiler-issued carrier selects dynamic sites.
lowerConstructorReplies :: ReplyRecipeCache -> Set TypeIdentity -> Int
  -> P (TypeGraph, [(ConstructorId, ConstructorReply)], ReplyRecipeCache, ReplyWork)
lowerConstructorReplies recipes carriers base = do
  known <- gets (toList . constructors)
  foldM lowerOne (emptyProjectedTypeGraph, [], recipes, mempty) known
 where
  lowerOne (prior, replies, currentRecipes, work) (issued, identity) =
    withIdentityResolver (issuedIdentityResolver issued) $ do
      let constructor = issuedDataCon issued
      case requestReplyIndex constructor of
        Nothing -> pure (prior,replies,currentRecipes,work)
        Just index -> do
          -- Nominal spelling locates candidates; the captured declaration ABI
          -- decides whether a field is the exact site carrier.
          matching <- fmap concat $ forM
            [carrier | Scaled _ ty <- dataConOrigArgTys constructor
              , Just (carrier, _) <- [splitTyConApp_maybe ty]] $ \carrier -> do
                resolver <- gets identityResolver
                case resolveTypeIdentity resolver carrier of
                  Right family | family `Set.member` carriers -> pure [carrier]
                  Right _ -> pure []
                  Left failure -> lift (Left (ConstructorIdentityIssuanceFailure failure))
          if atSite matching constructor index then
            pure (prior, replies ++ [(identity, ReplyAtSite)],currentRecipes,work)
          else do
            (graph, root, nextRecipes, nextWork) <- case lookupReplyRecipe issued currentRecipes of
              Just (existing, existingRoot) ->
                pure (existing, existingRoot, currentRecipes, work <> ReplyWork 0 1)
              Nothing -> do
                (newRoot,builder) <- lift $ either (Left . TypeEvidenceIssuanceFailure) Right
                  (runStateT (TypePolicy.internConstructorType constructor index)
                    TypePolicy.emptyTypeGraphBuilder)
                newGraph <- lift $ either (Left . TypeEvidenceIssuanceFailure) Right
                  (TypePolicy.finishTypeGraph builder)
                pure (newGraph, newRoot, retainReplyRecipe issued newGraph newRoot currentRecipes,
                  work <> ReplyWork 1 0)
            (lowered,rebase) <- lowerTypeGraph (base + graphNodeCount prior) graph [root]
            node <- rebase root
            let reply = case inputSite matching constructor of
                  Just (field,payload,capture) -> StaticReplyWithSite node field payload capture
                  Nothing -> StaticReply node
            pure (unionTypeGraphs prior lowered, replies ++ [(identity, reply)],
              nextRecipes,nextWork)
  -- Only the original nominal carrier authorizes an erased field. Closed
  -- replies remain independent of this site's input and eventual result.
  inputSite selectedCarriers constructor
    | not (erasedConstraints constructor) = Nothing
    | Nothing <- constructorSourceFieldProjection constructor = Nothing
    | otherwise = case
        [ (fromIntegral ordinal, fromIntegral payload,
            fmap (fromIntegral . fst) (lastInput inputs >>= \(index, ty) ->
              if eqType ty (originals !! payload) then Just (index, ty) else Nothing))
        | (ordinal, (original, representation)) <- zip [0 :: Int ..] (zip originals runtime)
        , ordinal > 0
        , Just (carrier, [inputs, _]) <- [splitTyConApp_maybe original]
        , carrier `elem` selectedCarriers, eqType (unwrapType representation) intTy
        , let payload = if ordinal + 1 < length originals then ordinal + 1 else ordinal - 1
        , typePrimRep_maybe (runtime !! payload) == Just [GHC.BoxedRep (Just GHC.Lifted)] ] of
          [evidence] -> Just evidence
          _ -> Nothing
    where
      originals = [ty | Scaled _ ty <- dataConOrigArgTys constructor]
      runtime = maybe [] (map snd) (constructorSourceFieldProjection constructor)
  erasedConstraints constructor =
    all ((== Just []) . typePrimRep_maybe) (dataConTheta constructor)
  lastInput inputs = go 0 inputs
    where
      go index ty = case splitTyConApp_maybe ty of
        Just (cons, [_, input, rest]) | cons == promotedConsDataCon ->
          case splitTyConApp_maybe rest of
            Just (nil, [_]) | nil == promotedNilDataCon -> Just (index, input)
            _ -> go (index + 1) rest
        _ -> Nothing
  atSite selectedCarriers constructor reply = case constructorSourceFieldProjection constructor of
    Just ((first, runtimeFirst) : _) ->
      case splitTyConApp_maybe first of
        Just (carrier, [_, carrierReply]) ->
          erasedConstraints constructor
            && carrier `elem` selectedCarriers && eqType carrierReply reply
            && eqType (unwrapType runtimeFirst) intTy
        _ -> False
    _ -> False

-- Scope and declaration edges remain finite through selection and lowering.
-- Only final publication interns them into one output arena.
lowerTypeGraph :: Int -> TypePolicy.TypeGraph -> [TypeNodeId]
  -> P (TypeGraph, TypeNodeId -> P TypeNodeId)
lowerTypeGraph base graph roots = do
  selected <- lift (selectTypeGraph graph roots)
  lowerSelectedTypeGraph base selected

-- A node number is local to its acquisition arena. A complete module can
-- already have interned a declaration through a different site. Traverse
-- from the ordered roots instead, keeping original keys only for lookups.
-- Validation, constructor interning and emission must all use this order.
data SelectedTypeGraph = SelectedTypeGraph TypePolicy.TypeGraph [(Int,TypePolicy.TypeNodeG)]

selectTypeGraph :: TypePolicy.TypeGraph -> [TypeNodeId]
  -> Either ProjectionError SelectedTypeGraph
selectTypeGraph _ [] = Right (SelectedTypeGraph TypePolicy.emptyTypeGraph [])
selectTypeGraph graph roots = go Set.empty [] roots
 where
  go _ ordered [] = Right (SelectedTypeGraph graph (reverse ordered))
  go visited ordered (node : pending)
    | index `Set.member` visited = go visited ordered pending
    | Just value <- IntMap.lookup index (TypePolicy.tgNodes graph) =
        go (Set.insert index visited) ((index,value) : ordered)
          (map snd (graphOutgoing graph index) ++ pending)
    | otherwise = Left (UnsupportedPreparedShape "finite type graph contains an out-of-range node")
   where index = typeNodeIndex node

lowerSelectedTypeGraph :: Int -> SelectedTypeGraph
  -> P (TypeGraph, TypeNodeId -> P TypeNodeId)
lowerSelectedTypeGraph = lowerSelectedTypeGraphWithPlan Nothing

lowerSelectedTypeGraphWithPlan :: Maybe ModuleEvidencePlan -> Int -> SelectedTypeGraph
  -> P (TypeGraph, TypeNodeId -> P TypeNodeId)
lowerSelectedTypeGraphWithPlan plan base (SelectedTypeGraph original entries) = do
  rewritten <- forM entries $ \(index,node) -> (index,) <$> rewriteDeclaration index node
  let roots = [TypeNodeId (fromIntegral index) | (index,TypeRoot{}) <- rewritten]
      outgoing (TypeDeclaration _ _ (OpaqueDeclaration _ _) _) edges =
        [(role,target) | (role,target) <- edges, not (isConstructorEdge role)]
      outgoing _ edges = edges
      rewrittenGraph = TypeGraph (IntMap.fromList rewritten) (IntMap.fromList
        [(index,outgoing node edges) | (index,node) <- rewritten
          , Just edges <- [IntMap.lookup index (TypePolicy.tgEdges original)]])
  SelectedTypeGraph selected ordered <- lift (selectTypeGraph rewrittenGraph roots)
  let mapping = IntMap.fromList
        [(old, TypeNodeId (fromIntegral (base + offset))) | (offset, (old,_)) <- zip [0 :: Int ..] ordered]
      rebase (TypeNodeId raw) = maybe
        (failShape "finite type graph selection omitted a referenced node") pure
        (IntMap.lookup (fromIntegral raw) mapping)
  nodes <- forM ordered $ \(index, node) -> do
    converted <- case plan of
      Nothing -> lowerEvidenceNode internConstructor node
      Just owner -> instantiateEvidenceNode owner index node
    target <- rebase (TypeNodeId (fromIntegral index))
    pure (typeNodeIndex target, converted)
  edges <- forM [(index, targets) | (index,_) <- ordered
      , Just targets <- [IntMap.lookup index (TypePolicy.tgEdges selected)]] $ \(index, targets) -> do
    source <- rebase (TypeNodeId (fromIntegral index))
    converted <- case plan of
      Nothing -> traverse (\(role, target) -> (,) <$> lowerEvidenceRole role <*> rebase target) targets
      Just owner -> do
        recipe <- lift (lookupEvidenceRecipe owner index)
        let keepConstructors = any (isConstructorEdge . fst) targets
        traverse (\(_, target, role) -> (,) <$> lift role <*> rebase target)
          [edge | edge@(role, _, _) <- recipeEdges recipe
            , not (isConstructorEdge role) || keepConstructors]
    pure (typeNodeIndex source, converted)
  pure (TypeGraph (IntMap.fromDistinctAscList nodes) (IntMap.fromDistinctAscList edges), rebase)
 where
  isConstructorEdge TypeConstructor{} = True
  isConstructorEdge _ = False
  rewriteDeclaration index node = case node of
    TypeDeclaration constructor flags form restriction -> do
      attempted <- tryRepresentation $ case form of
        DataDeclaration -> do
          mapM_ verifyTemplate
            [target | (TypeConstructor _, target) <- graphOutgoing original index]
          pure form
        TextDeclaration -> do
          authority <- gets textUnit
          case (authority, nameModule_maybe (GHC.tyConName constructor)) of
            (Just (TextUnitAuthority expected), Just owner) | moduleUnit owner == expected ->
              internNodeConstructors index constructor >> pure form
            _ -> lift (Left (InvalidPreparedIdentity
              "Text graph candidate lacks its selected compiler package identity"))
        IntegerDeclaration -> internNodeConstructors index constructor >> pure form
        NaturalDeclaration -> internNodeConstructors index constructor >> pure form
        _ -> pure form
      converted <- case attempted of
        Right value -> pure value
        Left (InvalidPreparedLayout _) -> pure (OpaqueDeclaration NominalConstructor "layout")
        Left (InvalidPreparedRepresentation _) -> pure (OpaqueDeclaration NominalConstructor "representation")
        Left failure -> lift (Left failure)
      pure (TypeDeclaration constructor flags converted restriction)
    _ -> pure node
  internNodeConstructors index constructor = case plan of
    Nothing -> mapM_ internConstructor (GHC.tyConDataCons constructor)
    Just owner -> do
      recipe <- lift (lookupEvidenceRecipe owner index)
      mapM_ (\checked -> lift checked >>= internCheckedConstructor) (recipeConstructors recipe)
  verifyTemplate target = case IntMap.lookup (typeNodeIndex target) (TypePolicy.tgNodes original) of
    Just (TypeConstructorTemplate constructor) -> do
      sourceReps <- case plan of
        Nothing -> checkEvidenceTemplate original target constructor
        Just owner -> lift (lookupEvidenceRecipe owner (typeNodeIndex target) >>= recipeTemplate)
      ConstructorId identity <- case plan of
        Nothing -> internConstructor constructor
        Just owner -> do
          recipe <- lift (lookupEvidenceRecipe owner (typeNodeIndex target))
          case recipeConstructors recipe of
            [checked] -> lift checked >>= internCheckedConstructor
            _ -> failShape "planned constructor template has invalid occurrence count"
      declared <- gets (fmap constructorFieldReps . Seq.lookup (fromIntegral identity) . constructorDecls)
      unless (declared == Just sourceReps)
        (failLayout "original field template differs from its physical constructor declaration")
    _ -> failShape "finite type declaration names a non-constructor template"

checkEvidenceTemplate :: TypePolicy.TypeGraph -> TypeNodeId -> DataCon -> P [RuntimeRep]
checkEvidenceTemplate original target constructor = do
  let sourceFields = dataConOrigArgTys constructor
      unpacked = any isUnpacked (dataConImplBangs constructor)
  sourceReps <- traverse oneSourceRep sourceFields
  issued <- traverse (projectRep . snd)
    [(ordinal, rep) | (TypeField ordinal rep, _) <- graphOutgoing original (typeNodeIndex target)]
  runtimeReps <- concat <$> traverse (\(Scaled _ fieldType) -> repsForType fieldType)
    (dataConRepArgTys constructor)
  resultReps <- repsForType (dataConOrigResTy constructor)
  unless (not unpacked && sourceReps == issued && sourceReps == runtimeReps
      && length sourceFields == length runtimeReps && resultReps == [LiftedRefRep])
    (failLayout "original constructor field template is not one-to-one with its runtime layout")
  pure sourceReps
 where
  oneSourceRep (Scaled _ fieldType) = do
    reps <- repsForType fieldType
    case reps of
      [rep] -> pure rep
      _ -> failLayout "original source field is void, flattened, or split"
  isUnpacked HsUnpack{} = True
  isUnpacked _ = False

lowerEvidenceNode :: (DataCon -> P constructor) -> TypeNodeF DataCon GHC.TyCon GHC.PrimRep -> P (TypeNodeF constructor TypeIdentity RuntimeRep)
lowerEvidenceNode intern node = case node of
  TypeRoot domain flags rendered -> pure (TypeRoot domain flags rendered)
  TypeDeclaration constructor flags form restriction -> do
    converted <- case form of
      DataDeclaration -> pure DataDeclaration
      NewtypeDeclaration arity -> pure (NewtypeDeclaration arity)
      TextDeclaration -> pure TextDeclaration
      IntegerDeclaration -> pure IntegerDeclaration
      NaturalDeclaration -> pure NaturalDeclaration
      ScalarDeclaration rep -> ScalarDeclaration <$> projectRep rep
      OpaqueDeclaration headKind reason -> pure (OpaqueDeclaration headKind reason)
    identity <- resolveProjectedTypeIdentity constructor
    pure (TypeDeclaration identity flags converted restriction)
  TypeConstructorTemplate constructor -> TypeConstructorTemplate <$> intern constructor
  TypeBound index -> pure (TypeBound index)
  TypeNominalApplication -> pure TypeNominalApplication
  TypeApplication -> pure TypeApplication
  TypeFunction flag -> pure (TypeFunction flag)
  TypeForAll flag -> pure (TypeForAll flag)
  TypeLiteral literal -> pure (TypeLiteral literal)

lowerEvidenceRole :: TypeEdgeRoleF GHC.PrimRep -> P (TypeEdgeRoleF RuntimeRep)
lowerEvidenceRole role = case role of
  TypeBinderKind index -> pure (TypeBinderKind index)
  TypeBody -> pure TypeBody
  TypeHead -> pure TypeHead
  TypeArgument index -> pure (TypeArgument index)
  TypeFunctionEdge -> pure TypeFunctionEdge
  TypeApplyArgument -> pure TypeApplyArgument
  TypeMultiplicity -> pure TypeMultiplicity
  TypeDomain -> pure TypeDomain
  TypeCodomain -> pure TypeCodomain
  TypeKind -> pure TypeKind
  TypeConstructor tag -> pure (TypeConstructor tag)
  TypeField index rep -> TypeField index <$> projectRep rep
  TypeAliasRhs -> pure TypeAliasRhs

constructorsForTypeGraph :: TypePolicy.TypeGraph -> [TypeNodeId]
  -> Either ProjectionError [DataCon]
constructorsForTypeGraph graph roots = constructorsForSelectedTypeGraph <$> selectTypeGraph graph roots

constructorsForSelectedTypeGraph :: SelectedTypeGraph -> [DataCon]
constructorsForSelectedTypeGraph (SelectedTypeGraph _ nodes) = concatMap (constructorsForEvidenceNode . snd) nodes

constructorsForEvidenceNode :: TypeNodeF DataCon GHC.TyCon GHC.PrimRep -> [DataCon]
constructorsForEvidenceNode (TypeConstructorTemplate constructor) = [constructor]
constructorsForEvidenceNode (TypeDeclaration constructor _ form _) = case form of
    TextDeclaration -> GHC.tyConDataCons constructor
    IntegerDeclaration -> GHC.tyConDataCons constructor
    NaturalDeclaration -> GHC.tyConDataCons constructor
    _ -> []
constructorsForEvidenceNode _ = []

graphOutgoing :: TypeGraphF constructor identity rep -> Int -> [(TypeEdgeRoleF rep, TypeNodeId)]
graphOutgoing graph index = IntMap.findWithDefault [] index (typeGraphEdges graph)

typeNodeIndex :: TypeNodeId -> Int
typeNodeIndex (TypeNodeId raw) = fromIntegral raw

graphNodeCount :: TypeGraphF constructor identity rep -> Int
graphNodeCount = IntMap.size . typeGraphNodes

emptyProjectedTypeGraph :: TypeGraph
emptyProjectedTypeGraph = TypeGraph IntMap.empty IntMap.empty

unionTypeGraphs :: TypeGraph -> TypeGraph -> TypeGraph
unionTypeGraphs first second = TypeGraph
  (IntMap.union (typeGraphNodes first) (typeGraphNodes second))
  (IntMap.union (typeGraphEdges first) (typeGraphEdges second))

-- One final arena coalesces equal declarations and scoped syntax from all
-- prepared inputs. Nominal collisions compare complete formal outgoing edges.
data TypeArena = TypeArena
  { arenaNodes :: !(IntMap.IntMap (Maybe TypeNode))
  , arenaEdges :: !(IntMap.IntMap [(TypeEdgeRoleF RuntimeRep, TypeNodeId)])
  , arenaDeclarations :: !(Map TypeIdentity TypeNodeId)
  , arenaExpressions :: !(Map (TypeNode, [(TypeEdgeRoleF RuntimeRep, TypeNodeId)]) TypeNodeId)
  , arenaOriginals :: !(IntMap.IntMap TypeNodeId)
  , arenaNext :: !Word32
  , arenaWork :: !Int
  , arenaBytes :: !Int
  }

type Assemble = StateT TypeArena (Either ProjectionError)

assembleTypeGraph :: TypeGraph -> Either ProjectionError (TypeGraph, TypeNodeId -> Either ProjectionError TypeNodeId)
assembleTypeGraph original = do
  let initial = TypeArena IntMap.empty IntMap.empty Map.empty Map.empty IntMap.empty 0 0 0
  (_, final) <- runStateT (do
    -- Reserve every nominal owner before following expressions. Expression
    -- edges form a DAG; declaration/template links can be mutually recursive.
    mapM_ reserveDeclaration declarations
    mapM_ completeDeclaration declarations
    mapM_ intern [TypeNodeId (fromIntegral index)
      | (index, TypeRoot{}) <- IntMap.toAscList (typeGraphNodes original)]) initial
  nodes <- traverse completed (IntMap.toAscList (arenaNodes final))
  let graph = TypeGraph (IntMap.fromAscList nodes) (arenaEdges final)
      rebase identity = maybe (Left (UnsupportedPreparedShape "final type arena omitted a selected root")) Right
        (IntMap.lookup (typeNodeIndex identity) (arenaOriginals final))
  pure (graph, rebase)
 where
  failure :: Text -> Assemble a
  failure detail = lift (Left (UnsupportedPreparedShape detail))
  completed (index, Just node) = Right (index, node)
  completed (_, Nothing) = Left (UnsupportedPreparedShape "final type arena has an incomplete reservation")
  intern :: TypeNodeId -> Assemble TypeNodeId
  intern old = do
    work <- gets ((+ 1) . arenaWork)
    if work > 16777216 then lift (Left (TypeEvidenceIssuanceFailure TypePolicy.TypeGraphWorkLimit))
      else modify' (\arena -> arena { arenaWork = work })
    known <- gets (IntMap.lookup (typeNodeIndex old) . arenaOriginals)
    case known of
      Just identity -> pure identity
      Nothing -> case IntMap.lookup (typeNodeIndex old) (typeGraphNodes original) of
        Nothing -> failure "final type arena input contains an invalid reference"
        Just node@TypeDeclaration{} -> internDeclaration old node
        Just node -> do
          edges <- convertedEdges old
          let key = (semanticWeight node, edges)
          duplicate <- gets (Map.lookup key . arenaExpressions)
          identity <- case duplicate of
            Just existing -> pure existing
            Nothing -> do
              reserved <- reserve
              publish reserved node edges
              modify' (\arena -> arena
                { arenaExpressions = Map.insert key reserved (arenaExpressions arena) })
              pure reserved
          remember old identity
          pure identity
  declarations = [(TypeNodeId (fromIntegral index), node)
    | (index, node@TypeDeclaration{}) <- IntMap.toAscList (typeGraphNodes original)]
  reserveDeclaration :: (TypeNodeId, TypeNode) -> Assemble ()
  reserveDeclaration (old, TypeDeclaration symbol _ _ _) = do
    duplicate <- gets (Map.lookup symbol . arenaDeclarations)
    identity <- case duplicate of
      Just existing -> pure existing
      Nothing -> do
        reserved <- reserve
        modify' (\arena -> arena
          { arenaDeclarations = Map.insert symbol reserved (arenaDeclarations arena) })
        pure reserved
    remember old identity
  reserveDeclaration _ = failure "final type arena declaration category mismatch"
  completeDeclaration :: (TypeNodeId, TypeNode) -> Assemble ()
  completeDeclaration (old, node) = do
    known <- gets (IntMap.lookup (typeNodeIndex old) . arenaOriginals)
    identity <- maybe (failure "final type arena declaration has no owner") pure known
    edges <- convertedEdges old
    previous <- gets (IntMap.lookup (typeNodeIndex identity) . arenaNodes)
    case previous of
      Just Nothing -> publish identity node edges
      Just (Just existing) -> do
        existingEdges <- gets (IntMap.findWithDefault [] (typeNodeIndex identity) . arenaEdges)
        unless (semanticWeight existing == semanticWeight node && existingEdges == edges)
          (lift (Left (TypeEvidenceIssuanceFailure TypePolicy.TypeGraphOriginalDeclarationMismatch)))
      _ -> failure "final type arena declaration has no reservation"
  internDeclaration old _ = do
    known <- gets (IntMap.lookup (typeNodeIndex old) . arenaOriginals)
    maybe (failure "final type arena declaration was not reserved") pure known
  convertedEdges old = traverse (\(role, target) -> (role,) <$> intern target)
    (graphOutgoing original (typeNodeIndex old))
  remember old identity = modify' (\arena -> arena
    { arenaOriginals = IntMap.insert (typeNodeIndex old) identity (arenaOriginals arena) })
  reserve :: Assemble TypeNodeId
  reserve = do
    next <- gets arenaNext
    when (next >= 65535) (lift (Left (TypeEvidenceIssuanceFailure TypePolicy.TypeGraphNodeLimit)))
    let identity = TypeNodeId next
    modify' (\arena -> arena
      { arenaNodes = IntMap.insert (fromIntegral next) Nothing (arenaNodes arena)
      , arenaNext = next + 1 })
    pure identity
  publish :: TypeNodeId -> TypeNode -> [(TypeEdgeRoleF RuntimeRep, TypeNodeId)] -> Assemble ()
  publish identity node edges = do
    let cost = 32 + nodeTextBytes node + length edges * 32
    bytes <- gets ((+ cost) . arenaBytes)
    when (bytes > 16777216) (lift (Left (TypeEvidenceIssuanceFailure TypePolicy.TypeGraphByteLimit)))
    work <- gets ((+ cost) . arenaWork)
    when (work > 16777216) (lift (Left (TypeEvidenceIssuanceFailure TypePolicy.TypeGraphWorkLimit)))
    modify' (\arena -> arena
      { arenaWork = work
      , arenaNodes = IntMap.insert (typeNodeIndex identity) (Just node) (arenaNodes arena)
      , arenaEdges = IntMap.insert (typeNodeIndex identity) edges (arenaEdges arena)
      , arenaBytes = bytes })
  semanticWeight (TypeRoot domain flags _) = TypeRoot domain flags ""
  semanticWeight (TypeDeclaration symbol flags (OpaqueDeclaration headKind _) restriction) =
    TypeDeclaration symbol flags (OpaqueDeclaration headKind "") restriction
  semanticWeight node = node
  nodeTextBytes node = case node of
    TypeRoot _ flags rendered -> length flags + utf8Bytes rendered
    TypeDeclaration symbol flags form _ -> length flags
      + BS.length (toStrictByteString (encodeTypeIdentity symbol))
      + case form of OpaqueDeclaration _ reason -> utf8Bytes reason; _ -> 0
    TypeLiteral (NaturalTypeLiteral value) -> utf8Bytes value
    TypeLiteral (SymbolTypeLiteral value) -> utf8Bytes value
    _ -> 0
  utf8Bytes = BS.length . TextEncoding.encodeUtf8

tryRepresentation :: P a -> P (Either ProjectionError a)
tryRepresentation action = StateT $ \machineState -> case runStateT action machineState of
  Left failure -> Right (Left failure, machineState)
  Right (value, next) -> Right (Right value, next)

lowerDelivery :: Effect.SiteDelivery -> SiteDelivery
lowerDelivery delivery = case delivery of
  Effect.DeliverHostAnswer -> HostAnswer
  Effect.DeliverLiveReentry -> LiveReentry
  Effect.DeliverExitCellFill -> ExitCellFill
  Effect.DeliverTerminalCapture -> TerminalCapture

registerBindingArities :: CgStgTopBinding -> P ()
registerBindingArities (StgTopStringLit _ _) = pure ()
registerBindingArities (StgTopLifted binding) = registerBindingEntryArities binding

registerBindingEntryArities :: CgStgBinding -> P ()
registerBindingEntryArities (StgNonRec binder rhs) = registerRhsEntryArity binder rhs
registerBindingEntryArities (StgRec pairs) =
  mapM_ (uncurry registerRhsEntryArity) pairs

registerRhsEntryArity :: Id -> CgStgRhs -> P ()
registerRhsEntryArity binder (StgRhsClosure _ _ _ parameters _ _) =
  modify' (\current -> current
    { entryArities = extendVarEnv (entryArities current) binder (length parameters) })
registerRhsEntryArity _ _ = pure ()

projectTop :: PreparedModule -> CgStgTopBinding -> P (Group TopBinding)
projectTop prepared (StgTopStringLit binder bytes) = do
  identity <- requireTopValue binder
  symbol <- topIdentity binder
  validateExpectedEntry prepared binder (Bytes bytes)
  pure (NonRecursive (TopBinding symbol
    (HeapBinding identity (Bytes bytes))))
projectTop prepared (StgTopLifted (StgNonRec binder rhs)) =
  NonRecursive <$> projectTopPair prepared binder rhs
projectTop prepared (StgTopLifted (StgRec pairs)) =
  Recursive <$> mapM (uncurry (projectTopPair prepared)) pairs

projectTopPair :: PreparedModule -> Id -> CgStgRhs -> P TopBinding
projectTopPair prepared binder rhs = do
  symbol <- topIdentity binder
  formatting <- formattingSpecFor binder
  time <- timeSpecFor binder
  json <- jsonSpecFor binder
  let project = case deferredFunction binder of
        Just deferred -> projectDeferredRhs binder deferred rhs
        Nothing -> case json of
          Just spec -> projectJsonRhs spec rhs
          Nothing -> case time of
            Just spec -> projectTimeRhs spec rhs
            Nothing -> maybe (projectRhs binder rhs)
              (\spec -> projectFormattingRhs spec rhs) formatting
  projected <- project
  validateExpectedEntry prepared binder projected
  TopBinding symbol <$> (HeapBinding <$> requireTopValue binder <*> pure projected)

-- Recovery can prepare a provisional subset before its same-owner siblings
-- are available. Only selected emitted tops must satisfy the defining entry;
-- expected interface facts never substitute for the body's actual ABI.
validateExpectedEntry :: PreparedModule -> Id -> HeapRhs -> P ()
validateExpectedEntry prepared binder rhs =
  case preparedExpectedEntry prepared binder of
    Nothing -> pure ()
    Just original -> do
      (required, requiresEvaluated) <- importedEntry original
      (offered, evaluated) <- case rhs of
        Function signature _ _ _ -> (\entry -> (Just entry, True)) <$> signatureForId signature
        Thunk signature _ _ _ -> (\entry -> (Just entry, False)) <$> signatureForId signature
        Constructor{} -> pure (Nothing, True)
        Bytes{} -> pure (Nothing, True)
      let entryMatches = case importedIdLFInfo original of
            LFUnknown{} -> True
            _ -> offered == required
      unless (entryMatches
          && (not requiresEvaluated || evaluated)) $ do
        symbol <- topIdentity binder
        let failure = RecoveredEntryContractMismatch symbol
              required requiresEvaluated offered evaluated
        admission <- gets entryContractAdmission
        case admission of
          FinalEntryContracts -> lift (Left failure)
          DeferredEntryContracts -> modify' (\current -> current
            { entryContractFailures = failure : entryContractFailures current })

formattingSpecFor :: Id -> P (Maybe FormattingSpec)
formattingSpecFor binder = do
  authority <- gets formattingAuthority
  case authority of
    Nothing -> pure Nothing
    Just owner -> case classifyFormatting owner binder of
      Left failure -> failShape (Text.pack (show failure))
      Right result -> pure result

timeSpecFor :: Id -> P (Maybe TimeSpec)
timeSpecFor binder = do
  authority <- gets timeAuthority
  case authority of
    Nothing -> pure Nothing
    Just owner -> case classifyTime owner binder of
      Left failure -> failShape (Text.pack (show failure))
      Right result -> pure result

jsonSpecFor :: Id -> P (Maybe JsonSpec)
jsonSpecFor binder = do
  authority <- gets jsonAuthority
  case authority of
    Nothing -> pure Nothing
    Just owner -> case classifyJson owner binder of
      Left failure -> failShape (Text.pack (show failure))
      Right result -> pure result

projectJsonRhs :: JsonSpec -> CgStgRhs -> P HeapRhs
projectJsonRhs (DecodeJson textDataCon left right)
    (StgRhsClosure _ _ ReEntrant parameters _ resultType) = withScope $ do
  actual <- concat <$> mapM (argumentRepsForType . varType) parameters
  result <- repsForType resultType
  unless (actual == [LiftedRefRep] && result == [LiftedRefRep])
    (failRepresentation "registered JSON parser has unexpected prepared entry reps")
  textConstructor <- internConstructor textDataCon
  left' <- internConstructor left
  right' <- internConstructor right
  textFields <- concat <$> mapM (repsForType . scaledThing) (dataConRepArgTys textDataCon)
  unless (textFields == [UnliftedRefRep, IntRep 64, IntRep 64])
    (failRepresentation "JSON parser Text constructor must contain byte array, offset, length")
  parameters' <- mapM bindValue parameters
  signature <- internSignature (Signature [LiftedRefRep] (Returns [LiftedRefRep]))
  body <- case parameters' of
    [input] -> jsonDecodeBody textDataCon textConstructor left' right' input
    _ -> failShape "registered JSON parser has unexpected prepared arity"
  pure (Function signature parameters' [] body)
 where scaledThing (Scaled _ ty) = ty
projectJsonRhs (EncodeJson textDataCon)
    (StgRhsClosure _ _ ReEntrant parameters _ resultType) = withScope $ do
  actual <- concat <$> mapM (argumentRepsForType . varType) parameters
  result <- repsForType resultType
  unless (actual == [LiftedRefRep] && result == [LiftedRefRep])
    (failRepresentation "registered JSON encoder has unexpected prepared entry reps")
  textFields <- concat <$> mapM (repsForType . scaledThing) (dataConRepArgTys textDataCon)
  unless (textFields == [UnliftedRefRep, IntRep 64, IntRep 64])
    (failRepresentation "JSON encoder Text constructor must contain byte array, offset, length")
  parameters' <- mapM bindValue parameters
  signature <- internSignature (Signature [LiftedRefRep] (Returns [LiftedRefRep]))
  encodeSignature <- internSignature (Signature [LiftedRefRep] (Returns [LiftedRefRep]))
  encode <- internSyntheticOperation Schema.JsonEncodeIdentity encodeSignature
  body <- case parameters' of
    [input] -> pure (Operation encode [Ref (Local input)])
    _ -> failShape "registered JSON encoder has unexpected prepared arity"
  pure (Function signature parameters' [] body)
 where scaledThing (Scaled _ ty) = ty
projectJsonRhs _ _ = failShape "registered JSON anchor is not a reentrant closure"

jsonDecodeBody :: DataCon -> ConstructorId -> ConstructorId -> ConstructorId -> ValueId -> P Expr
jsonDecodeBody textDataCon textConstructor left right input = do
  enter <- internSignature (Signature [] (Returns [LiftedRefRep]))
  parseSignature <- internSignature (Signature
    [UnliftedRefRep, IntRep 64, IntRep 64] (Returns [LiftedRefRep]))
  parse <- internSyntheticOperation (Schema.JsonDecodeIdentity left right) parseSignature
  inputCase <- freshValue
  rawBytes <- freshValue
  rawOffset <- freshValue
  rawLength <- freshValue
  textFamily <- AlgebraicCase <$> resolveProjectedTypeIdentity (dataConTyCon textDataCon)
  let parsed = Operation parse
        [Ref (Local rawBytes), Ref (Local rawOffset), Ref (Local rawLength)]
  pure (Case (Enter (Ref (Local input)) enter) inputCase (Returns [LiftedRefRep]) textFamily
    [Alternative (ConstructorPattern textConstructor) [rawBytes, rawOffset, rawLength] parsed])

-- A registered wrapper is a normal function top. The source body has already
-- established non-bottoming demand facts in GHC; only its dependencies and
-- executable body are replaced at this projection boundary.
projectFormattingRhs :: FormattingSpec -> CgStgRhs -> P HeapRhs
projectFormattingRhs spec (StgRhsClosure _ _ ReEntrant parameters _ resultType) = withScope $ do
  let expected = case formattingKind spec of
        RenderDouble -> [LiftedRefRep]
        RenderDoublePrec -> [LiftedRefRep, LiftedRefRep]
  actual <- concat <$> mapM (argumentRepsForType . varType) parameters
  result <- repsForType resultType
  unless (actual == expected && result == [LiftedRefRep])
    (failRepresentation "registered formatting wrapper has unexpected prepared entry reps")
  textConstructor <- internConstructor (formattingTextConstructor spec)
  textFields <- concat <$> mapM (repsForType . scaledThing)
    (dataConRepArgTys (formattingTextConstructor spec))
  unless (textFields == [UnliftedRefRep, IntRep 64, IntRep 64])
    (failRepresentation "Text constructor must contain byte array, offset, length")
  parameters' <- mapM bindValue parameters
  signature <- internSignature (Signature expected (Returns [LiftedRefRep]))
  body <- formattingBody spec textConstructor parameters'
  pure (Function signature parameters' [] body)
  where scaledThing (Scaled _ ty) = ty
projectFormattingRhs _ _ = failShape "registered formatting wrapper is not a reentrant closure"

-- The shipped definition is deliberately opaque and returning so GHC may
-- learn strictness without learning a false result constructor. Projection
-- replaces its complete body, including higher-order uses of the top.
projectTimeRhs :: TimeSpec -> CgStgRhs -> P HeapRhs
projectTimeRhs spec (StgRhsClosure _ _ ReEntrant parameters _ resultType) = withScope $ do
  actual <- concat <$> mapM (argumentRepsForType . varType) parameters
  result <- repsForType resultType
  unless (actual == [LiftedRefRep] && result == [LiftedRefRep])
    (failRepresentation "registered time parser has unexpected prepared entry reps")
  let textDataCon = timeTextConstructor spec
  textConstructor <- internConstructor textDataCon
  textFields <- concat <$> mapM (repsForType . scaledThing) (dataConRepArgTys textDataCon)
  unless (textFields == [UnliftedRefRep, IntRep 64, IntRep 64])
    (failRepresentation "time parser Text constructor must contain byte array, offset, length")
  leftConstructor <- internConstructor (timeLeftConstructor spec)
  rightConstructor <- internConstructor (timeRightConstructor spec)
  parameters' <- mapM bindValue parameters
  signature <- internSignature (Signature [LiftedRefRep] (Returns [LiftedRefRep]))
  body <- case parameters' of
    [input] -> timeBody spec textConstructor leftConstructor rightConstructor input
    _ -> failShape "registered time parser has unexpected prepared arity"
  pure (Function signature parameters' [] body)
  where scaledThing (Scaled _ ty) = ty
projectTimeRhs _ _ = failShape "registered time parser is not a reentrant closure"

timeBody :: TimeSpec -> ConstructorId -> ConstructorId -> ConstructorId -> ValueId -> P Expr
timeBody spec textConstructor leftConstructor rightConstructor input = do
  enter <- internSignature (Signature [] (Returns [LiftedRefRep]))
  parseSignature <- internSignature (Signature
    [UnliftedRefRep, IntRep 64, IntRep 64]
    (Returns [IntRep 64, IntRep 64, UnliftedRefRep]))
  parse <- internSyntheticOperation
    (Schema.IntrinsicIdentity "prepared_parse_iso8601" Schema.CCall) parseSignature
  sizeSignature <- internSignature (Signature [UnliftedRefRep] (Returns [IntRep 64]))
  size <- internSyntheticOperation (Schema.PrimOpIdentity "sizeofByteArray#") sizeSignature
  intConstructor <- internConstructor intDataCon
  inputCase <- freshValue
  rawBytes <- freshValue
  rawOffset <- freshValue
  rawLength <- freshValue
  parseCase <- freshValue
  succeeded <- freshValue
  decisionCase <- freshValue
  millis <- freshValue
  errorBytes <- freshValue
  errorLengthCase <- freshValue
  errorLength <- freshValue
  errorText <- freshValue
  boxedMillis <- freshValue
  textFamily <- AlgebraicCase <$> resolveProjectedTypeIdentity (dataConTyCon (timeTextConstructor spec))
  intFamily <- AlgebraicCase <$> resolveProjectedTypeIdentity (dataConTyCon intDataCon)
  let failure = Case (Operation size [Ref (Local errorBytes)]) errorLengthCase
        (Returns [IntRep 64]) MultiValueCase
        [Alternative DefaultPattern [errorLength]
          (Case (Construct textConstructor
              [ Ref (Local errorBytes)
              , Scalar (IntLiteral 64 (BS.replicate 8 0))
              , Ref (Local errorLength)
              ]) errorText (Returns [LiftedRefRep]) PolymorphicCase
            [Alternative DefaultPattern []
              (Construct leftConstructor [Ref (Local errorText)])])]
      success = Case (Construct intConstructor [Ref (Local millis)]) boxedMillis
        (Returns [LiftedRefRep]) intFamily
        [Alternative DefaultPattern []
          (Construct rightConstructor [Ref (Local boxedMillis)])]
      decide = Case (Return [Ref (Local succeeded)]) decisionCase
        (Returns [IntRep 64]) (PrimitiveCase (IntRep 64))
        [ Alternative (LiteralPattern (IntLiteral 64 (BS.replicate 8 0))) [] failure
        , Alternative DefaultPattern [] success
        ]
      parsed = Case (Operation parse
          [Ref (Local rawBytes), Ref (Local rawOffset), Ref (Local rawLength)])
        parseCase (Returns [IntRep 64, IntRep 64, UnliftedRefRep]) MultiValueCase
        [Alternative DefaultPattern [succeeded, millis, errorBytes] decide]
  pure (Case (Enter (Ref (Local input)) enter) inputCase (Returns [LiftedRefRep]) textFamily
    [Alternative (ConstructorPattern textConstructor) [rawBytes, rawOffset, rawLength] parsed])

formattingBody :: FormattingSpec -> ConstructorId -> [ValueId] -> P Expr
formattingBody spec textConstructor parameters = do
  (boxedDouble, boxedPrecedence) <- case (formattingKind spec, parameters) of
    (RenderDouble, [value]) -> pure (value, Nothing)
    (RenderDoublePrec, [precedence, value]) -> pure (value, Just precedence)
    _ -> failShape "registered formatting wrapper has unexpected prepared arity"
  enter <- internSignature (Signature [] (Returns [LiftedRefRep]))
  doubleConstructor <- internConstructor doubleDataCon
  doubleCase <- freshValue
  rawDouble <- freshValue
  doubleFamily <- AlgebraicCase <$> resolveProjectedTypeIdentity (dataConTyCon doubleDataCon)
  let doubleAtom = Ref (Local rawDouble)
  rendered <- case formattingKind spec of
    RenderDouble -> renderText textConstructor RenderDouble [doubleAtom]
    RenderDoublePrec -> do
      precedence <- maybe
        (failShape "precedence wrapper omitted its boxed Int") pure boxedPrecedence
      needSignature <- internSignature (Signature [FloatRep 64] (Returns [IntRep 64]))
      need <- internSyntheticOperation
        (Schema.IntrinsicIdentity "prepared_double_needs_precedence" Schema.CCall)
        needSignature
      decision <- freshValue
      plain <- renderText textConstructor RenderDouble [doubleAtom]
      intConstructor <- internConstructor intDataCon
      intCase <- freshValue
      rawInt <- freshValue
      negative <- renderText textConstructor RenderDoublePrec
        [Ref (Local rawInt), doubleAtom]
      intFamily <- AlgebraicCase <$> resolveProjectedTypeIdentity (dataConTyCon intDataCon)
      let forcePrecedence = Case (Enter (Ref (Local precedence)) enter)
            intCase (Returns [LiftedRefRep]) intFamily
            [Alternative (ConstructorPattern intConstructor) [rawInt] negative]
      pure (Case (Operation need [doubleAtom]) decision (Returns [IntRep 64])
        (PrimitiveCase (IntRep 64))
        [ Alternative (LiteralPattern (IntLiteral 64 (BS.replicate 8 0))) [] plain
        , Alternative DefaultPattern [] forcePrecedence ])
  pure (Case (Enter (Ref (Local boxedDouble)) enter) doubleCase
    (Returns [LiftedRefRep]) doubleFamily
    [Alternative (ConstructorPattern doubleConstructor) [rawDouble] rendered])

renderText :: ConstructorId -> FormattingIntrinsic -> [Atom] -> P Expr
renderText textConstructor kind arguments = do
  let (label, argumentReps) = case kind of
        RenderDouble -> ("prepared_render_double_bytes", [FloatRep 64])
        RenderDoublePrec -> ("prepared_render_double_prec_bytes", [IntRep 64, FloatRep 64])
  renderSignature <- internSignature (Signature argumentReps (Returns [UnliftedRefRep]))
  render <- internSyntheticOperation (Schema.IntrinsicIdentity label Schema.CCall) renderSignature
  sizeSignature <- internSignature (Signature [UnliftedRefRep] (Returns [IntRep 64]))
  size <- internSyntheticOperation (Schema.PrimOpIdentity "sizeofByteArray#") sizeSignature
  bytesCase <- freshValue
  bytesValue <- freshValue
  lengthCase <- freshValue
  lengthValue <- freshValue
  let bytes = Ref (Local bytesValue)
      text = Construct textConstructor
        [bytes, Scalar (IntLiteral 64 (BS.replicate 8 0)), Ref (Local lengthValue)]
  pure (Case (Operation render arguments) bytesCase (Returns [UnliftedRefRep])
    MultiValueCase [Alternative DefaultPattern [bytesValue]
      (Case (Operation size [bytes]) lengthCase (Returns [IntRep 64])
        MultiValueCase [Alternative DefaultPattern [lengthValue] text])])

projectRhs :: Id -> CgStgRhs -> P HeapRhs
projectRhs binder (StgRhsClosure captures _ update parameters body resultType) = withScope $ do
  captureRefs <- mapM projectReference (dVarSetElems captures)
  parameterIds <- mapM bindValue parameters
  let callableArity = case update of
        ReEntrant -> length parameters
        _ -> 0
  resultContract <- resultContractFor binder callableArity resultType
  projectedBody <- projectBody resultContract resultType body
  case update of
    ReEntrant -> Function <$> (internSignature =<< signatureFor parameters resultContract)
      <*> pure parameterIds <*> pure captureRefs <*> pure projectedBody
    Updatable -> do
      signature <- internSignature (Signature [] resultContract)
      pure (Thunk signature Memoize captureRefs projectedBody)
    Stg.SingleEntry -> do
      signature <- internSignature (Signature [] resultContract)
      pure (Thunk signature Schema.SingleEntry captureRefs projectedBody)
    JumpedTo -> failShape ("heap binding marked JumpedTo: " <> symbolText (idSymbol "value" binder))
projectRhs _ (StgRhsCon _ con _ _ args _) = Constructor <$> internConstructor con <*> mapM projectArg args

-- | A bottoming enclosing binding need not call a statically bottoming callee
-- (a function parameter is the ordinary counterexample). Preserve that callee's
-- concrete result convention, then discharge the enclosing no-success promise
-- with an empty case. A returned value takes the typed integrity path, never a
-- fabricated successful result. Runtime-polymorphic dead ends still require
-- their own callee evidence; no representation is guessed for them.
projectBody :: ResultContract -> Type -> CgStgExpr -> P Expr
projectBody NoSuccess resultType body
  | Just _ <- typePrimRep_maybe resultType = do
      results <- Returns <$> repsForType resultType
      expression <- projectExpr results body
      binder <- freshValue
      pure (Case expression binder results MultiValueCase [])
projectBody expected _ body = projectExpr expected body

projectExpr :: ResultContract -> CgStgExpr -> P Expr
projectExpr expected (StgApp function args) = do
  knownJoins <- gets joins
  case lookupVarEnv knownJoins function of
    Just (join, parameterReps) -> do
      unless (length args == length parameterReps) $
        failShape "join argument count differs from its prepared parameters"
      Jump join <$> sequence (zipWith projectJoinArg parameterReps args)
    Nothing -> case args of
      [] -> do
        deadEnd <- deadEndApplicationSaturated function args
        if deadEnd
          then do
            callee <- Ref <$> projectReference function
            signature <- internSignature (Signature [] NoSuccess)
            pure (Enter callee signature)
          else do
            reps <- repsForType (varType function)
            case reps of
              [] -> pure (Return [])
              [LiftedRefRep] -> do
                callee <- Ref <$> projectReference function
                signature <- internSignature =<< signatureForApplication [] expected
                pure (Enter callee signature)
              [_] -> Return . pure . Ref <$> projectReference function
              _ -> failRepresentation "zero-argument STG application retains a multi-component variable"
      _ -> do
        projectedArgs <- mapM projectArg args
        callee <- Ref <$> projectReference function
        deadEnd <- deadEndApplicationSaturated function args
        signature <- if deadEnd
          then internSignature =<< signatureForArgsNoSuccess args
          else internSignature =<< signatureForApplication args expected
        pure (Call callee signature projectedArgs)
projectExpr _ (StgLit literal) = Return . pure <$> projectLiteralAtom literal
projectExpr _ (StgConApp con _ args _)
  | isUnboxedTupleDataCon con = Return <$> mapM projectArg args
  | otherwise = Construct <$> internConstructor con <*> mapM projectArg args
projectExpr _ (StgOpApp (StgPrimOp TagToEnumOp) args resultType) =
  projectTagToEnum args resultType
projectExpr _ (StgOpApp (StgPrimOp primop) args _)
  | primop `elem` [RaiseOp, RaiseDivZeroOp, RaiseUnderflowOp] = do
    signature <- internSignature =<< signatureForArgsNoSuccess args
    Operation <$> internOperation (StgPrimOp primop) signature <*> mapM projectArg args
projectExpr _ (StgOpApp op args resultType) = do
  signature <- internSignature =<< signatureForArgs args resultType
  Operation <$> internOperation op signature <*> mapM projectArg args
projectExpr expected (StgCase scrutinee binder altType alts) = do
  scrutineeResults <- case alts of
    [] | typePrimRep_maybe (varType binder) == Nothing -> pure NoSuccess
    _ -> Returns <$> repsForType (varType binder)
  projectedScrutinee <- projectExpr scrutineeResults scrutinee
  kind <- reconcileIntegerCase scrutineeResults <$> projectCaseKind altType
  (identity, alternatives) <- withScope $ do
    identity <- bindValue binder
    alternatives <- mapM (projectAlt expected altType) alts
    pure (identity, alternatives)
  pure (Case projectedScrutinee identity scrutineeResults kind
    (map (retagIntegerPattern kind) alternatives))
projectExpr expected (StgLet _ binding body) = withScope $
  Let <$> projectLocalGroup binding <*> projectExpr expected body
projectExpr expected (StgLetNoEscape _ binding body) = withScope $
  LetJoins <$> projectJoinGroup binding <*> projectExpr expected body
projectExpr expected (StgTick _ body) = projectExpr expected body

-- | A case binder of type @Word#@ may be scrutinized with @Int#@ alternatives
-- (and the reverse) once casts are erased. Same-width signed and unsigned
-- integers share one bit pattern, so the case takes the scrutinee's
-- representation and its literal patterns keep their bytes.
reconcileIntegerCase :: ResultContract -> CaseKind -> CaseKind
reconcileIntegerCase (Returns [actual]) (PrimitiveCase declared)
  | sameWidthInteger actual declared = PrimitiveCase actual
  where
    sameWidthInteger (IntRep a) (WordRep b) = a == b
    sameWidthInteger (WordRep a) (IntRep b) = a == b
    sameWidthInteger _ _ = False
reconcileIntegerCase _ kind = kind

retagIntegerPattern :: CaseKind -> Alternative -> Alternative
retagIntegerPattern (PrimitiveCase (WordRep bits))
  (Alternative (LiteralPattern (IntLiteral width bytes)) binders body)
  | width == bits = Alternative (LiteralPattern (WordLiteral width bytes)) binders body
retagIntegerPattern (PrimitiveCase (IntRep bits))
  (Alternative (LiteralPattern (WordLiteral width bytes)) binders body)
  | width == bits = Alternative (LiteralPattern (IntLiteral width bytes)) binders body
retagIntegerPattern _ alternative = alternative

-- | GHC supplies the complete enumeration through the result type. Lower its
-- zero-based tag to ordinary classified cases, never reconstruct a family from
-- constructors encountered elsewhere. An invalid tag takes the typed case-failure
-- path; there is no fabricated default constructor.
projectTagToEnum :: [StgArg] -> Type -> P Expr
projectTagToEnum [argument] resultType = do
  family <- case splitTyConApp_maybe resultType of
    Just (tycon, _) | GHC.isEnumerationTyCon tycon -> pure tycon
    _ -> failRepresentation "tagToEnum# requires GHC enumeration result evidence"
  bits <- gets (targetWordWidth . target)
  actual <- argumentRepsForType $ case argument of
    StgVarArg value -> varType value
    StgLitArg literal -> literalType literal
  unless (actual == [IntRep bits])
    (failRepresentation "tagToEnum# requires a machine Int argument")
  atom <- projectArg argument
  binder <- freshValue
  alternatives <- forM (GHC.tyConDataCons family) $ \constructor -> do
    identity <- internConstructor constructor
    let tag = toInteger (dataConTag constructor) - 1
    pure (Alternative (LiteralPattern (IntLiteral bits (integerBytes bits tag)))
      [] (Construct identity []))
  pure (Case (Return [atom]) binder (Returns [IntRep bits])
    (PrimitiveCase (IntRep bits)) alternatives)
projectTagToEnum _ _ = failRepresentation "tagToEnum# requires exactly one argument"

projectCaseKind :: AltType -> P CaseKind
projectCaseKind (AlgAlt tycon) = do
  -- Prepared dispatch recognizes a scrutinee by the descriptors its program
  -- declares for the family, so declare the whole family: a constructor the
  -- alternatives do not name (a host answer's, another program's) must reach
  -- the default rather than look like a foreign object. A constructor with
  -- no prepared layout cannot be built anywhere and stays undeclared.
  forM_ (GHC.tyConDataCons tycon) $ \constructor -> do
    attempted <- tryRepresentation (internConstructor constructor)
    case attempted of
      Right _ -> pure ()
      Left (InvalidPreparedRepresentation _) -> pure ()
      Left (InvalidPreparedLayout _) -> pure ()
      Left failure -> lift (Left failure)
  AlgebraicCase <$> resolveProjectedTypeIdentity tycon
projectCaseKind (PrimAlt rep) = PrimitiveCase <$> projectRep rep
projectCaseKind (MultiValAlt _) = pure MultiValueCase
projectCaseKind PolyAlt = pure PolymorphicCase

projectAlt :: ResultContract -> AltType -> CgStgAlt -> P Alternative
projectAlt expected (MultiValAlt _) (GenStgAlt (DataAlt con) binders body)
  | isUnboxedTupleDataCon con = withScope $ Alternative DefaultPattern
      <$> mapM bindValue binders <*> projectExpr expected body
projectAlt expected _ (GenStgAlt con binders body) = withScope $ Alternative <$> projectPattern con
  <*> mapM bindValue binders <*> projectExpr expected body

projectPattern :: AltCon -> P AlternativePattern
projectPattern DEFAULT = pure DefaultPattern
projectPattern (DataAlt con) = ConstructorPattern <$> internConstructor con
projectPattern (LitAlt literal) = LiteralPattern <$> projectLiteral literal

projectLocalGroup :: CgStgBinding -> P (Group HeapBinding)
projectLocalGroup (StgNonRec binder rhs) = do
  registerRhsEntryArity binder rhs
  projectedRhs <- projectRhs binder rhs
  identity <- bindValue binder
  pure (NonRecursive (HeapBinding identity projectedRhs))
projectLocalGroup (StgRec pairs) = do
  mapM_ (uncurry registerRhsEntryArity) pairs
  identities <- mapM (bindValue . fst) pairs
  Recursive <$> forM (zip identities pairs) (\(identity, (binder, rhs)) ->
    HeapBinding identity <$> projectRhs binder rhs)

projectJoinGroup :: CgStgBinding -> P (Group JoinBinding)
projectJoinGroup (StgNonRec binder rhs) = do
  registerRhsEntryArity binder rhs
  identity <- freshJoin
  projected <- projectJoin identity binder rhs
  parameterReps <- joinArgumentReps binder rhs
  modify' (\current -> current { joins = extendVarEnv (joins current) binder (identity, parameterReps) })
  pure (NonRecursive projected)
projectJoinGroup (StgRec pairs) = do
  mapM_ (uncurry registerRhsEntryArity) pairs
  identities <- mapM (uncurry bindJoin) pairs
  Recursive <$> forM (zip identities pairs) (\(identity, (binder, rhs)) ->
    projectJoin identity binder rhs)

projectJoin :: JoinId -> Id -> CgStgRhs -> P JoinBinding
projectJoin identity binder (StgRhsClosure _ _ JumpedTo parameters body resultType) = withScope $ do
  resultContract <- resultContractFor binder (length parameters) resultType
  JoinBinding identity <$> (internSignature =<< signatureFor parameters resultContract)
    <*> mapM bindValue parameters
    <*> projectBody resultContract resultType body
projectJoin _ binder _ = failShape
  ("let-no-escape binding lacks JumpedTo form: " <> symbolText (idSymbol "join" binder))

projectArg :: StgArg -> P Atom
projectArg (StgVarArg binder) = do
  reps <- repsForType (varType binder)
  if null reps then pure Void else Ref <$> projectReference binder
projectArg (StgLitArg literal) = projectLiteralAtom literal

-- GHC unarises sum tags as signed literals while join parameters use
-- the sum's unsigned slot convention. The actual prepared join determines
-- that convention; only same-width integer literals change their wire tag.
-- Variable references and other representations keep their typed identity.
projectJoinArg :: RuntimeRep -> StgArg -> P Atom
projectJoinArg expected argument = do
  actual <- argumentRepsForType $ case argument of
    StgVarArg binder -> varType binder
    StgLitArg literal -> literalType literal
  atom <- projectArg argument
  case (expected, atom) of
    (WordRep bits, Scalar (IntLiteral width bytes))
      | bits == width -> pure (Scalar (WordLiteral width bytes))
    (IntRep bits, Scalar (WordLiteral width bytes))
      | bits == width -> pure (Scalar (IntLiteral width bytes))
    _ | actual == [expected] -> pure atom
      | otherwise -> failRepresentation "join argument differs from its prepared parameter representation"

projectReference :: Id -> P ValueRef
projectReference binder | Just kind <- wiredInErrorKind binder =
  Local <$> internWiredInError binder kind
projectReference binder | Just deferred <- deferredFunction binder =
  Local <$> deferredFunctionReference binder deferred
projectReference binder = do
  known <- gets values
  case lookupVarEnv known binder of
    Just identity -> pure (Local identity)
    Nothing -> do
      topNames <- gets topSymbols
      tops <- gets topValues
      let symbol = lookupVarEnv topNames binder
      case nullaryWorkerConstructor binder of
        Just con -> case Map.lookup (fromMaybe (idSymbol "value" binder) symbol) tops of
          Just identity -> pure (Local identity)
          Nothing -> Local <$> internNullaryWorker binder con
        Nothing -> do
          generations <- gets retainedGenerations
          -- Non-nullary executable imports retain their exact generation even
          -- when a mixed local group also contains their definition.
          if Map.member (idSymbol "value" binder) generations
            then Global <$> internGlobal binder
            else do
              scope <- gets topScope
              case symbol of
                Just home -> case Map.lookup home tops of
                  Just identity -> pure (Local identity)
                  Nothing | importsResolvedTop scope home -> Global <$> internGlobal binder
                  Nothing -> lift (Left (MissingPreparedTop home))
                Nothing -> Global <$> internGlobal binder

deferredFunctionReference :: Id -> DeferredFunction -> P ValueId
deferredFunctionReference binder deferred = do
  topNames <- gets topSymbols
  tops <- gets topValues
  scope <- gets topScope
  case lookupVarEnv topNames binder of
    Just symbol -> case Map.lookup symbol tops of
      Just identity -> pure identity
      Nothing | importsResolvedTop scope symbol -> internDeferredFunction binder deferred
      Nothing -> lift (Left (MissingPreparedTop symbol))
    Nothing -> internDeferredFunction binder deferred

projectDeferredRhs :: Id -> DeferredFunction -> CgStgRhs -> P HeapRhs
projectDeferredRhs binder deferred
    (StgRhsClosure _ _ ReEntrant parameters _ resultType) = withScope $ do
  result <- resultContractFor binder (length parameters) resultType
  actual <- signatureFor parameters result
  requireDeferredSignature binder deferred (Just actual)
  parameterIds <- mapM bindValue parameters
  deferredFunctionRhs deferred parameterIds
projectDeferredRhs binder deferred _ = do
  requireDeferredSignature binder deferred Nothing
  failShape "unreachable deferred function signature check"

internDeferredFunction :: Id -> DeferredFunction -> P ValueId
internDeferredFunction binder deferred = do
  let symbol = idSymbol "value" binder
  existing <- gets (Map.lookup symbol . implicitValues)
  case existing of
    Just identity -> pure identity
    Nothing -> do
      (actual, _) <- importedEntry binder
      requireDeferredSignature binder deferred actual
      identity <- freshValue
      parameters <- mapM (const freshValue)
        (signatureArguments (deferredSignature deferred))
      rhs <- deferredFunctionRhs deferred parameters
      modify' (\current -> current
        { implicitValues = Map.insert symbol identity (implicitValues current)
        , implicitTops = TopBinding symbol (HeapBinding identity rhs) : implicitTops current
        })
      pure identity

requireDeferredSignature
  :: Id -> DeferredFunction -> Maybe Signature -> P ()
requireDeferredSignature binder deferred actual =
  unless (actual == Just (deferredSignature deferred))
    (lift (Left (DeferredFunctionSignatureMismatch (idSymbol "value" binder)
      (deferredSignature deferred) actual)))

deferredFunctionRhs :: DeferredFunction -> [ValueId] -> P HeapRhs
deferredFunctionRhs deferred parameters = do
  let signatureValue = deferredSignature deferred
      arguments = zipWith deferredArgument
        (signatureArguments signatureValue) parameters
  signature <- internSignature signatureValue
  operation <- internSyntheticOperation
    (Schema.CapabilityIdentity (deferredCapability deferred)) signature
  pure (Function signature parameters [] (Operation operation arguments))

deferredArgument :: RuntimeRep -> ValueId -> Atom
deferredArgument VoidRep _ = Void
deferredArgument _ identity = Ref (Local identity)

-- | Synthesized functions preserve bare references and partial application;
-- failure occurs only upon saturation, through an ordinary operation body.
internWiredInError :: Id -> Schema.WiredInErrorKind -> P ValueId
internWiredInError binder kind = do
  let symbol = idSymbol "value" binder
  existing <- gets (Map.lookup symbol . implicitValues)
  case existing of
    Just identity -> pure identity
    Nothing -> do
      identity <- freshValue
      parameters <- if kind == Schema.WiredAbsentSumField then pure []
        else pure <$> freshValue
      signature <- internSignature (Signature
        (map (const AddressRep) parameters) NoSuccess)
      operation <- internSyntheticOperation (Schema.WiredInErrorIdentity kind) signature
      let rhs = Function signature parameters []
            (Operation operation (map (Ref . Local) parameters))
      modify' (\current -> current
        { implicitValues = Map.insert symbol identity (implicitValues current)
        , implicitTops = TopBinding symbol (HeapBinding identity rhs) : implicitTops current
        })
      pure identity

-- | Materialize one ordinary constructor top per authoritative worker identity.
-- These field-free objects precede source tops and need no body recovery.
internNullaryWorker :: Id -> DataCon -> P ValueId
internNullaryWorker binder con = do
  let symbol = idSymbol "value" binder
  existing <- gets (Map.lookup symbol . implicitValues)
  case existing of
    Just identity -> pure identity
    Nothing -> do
      collision <- gets (Map.member symbol . topValues)
      if collision
        then failIdentity ("constructor worker collides with prepared top: " <> symbolText symbol)
        else pure ()
      constructor <- internConstructor con
      identity <- freshValue
      modify' (\current -> current
        { implicitValues = Map.insert symbol identity (implicitValues current)
        , implicitTops = TopBinding symbol (HeapBinding identity (Constructor constructor []))
            : implicitTops current
        })
      pure identity

bindingBinders :: CgStgBinding -> [Id]
bindingBinders (StgNonRec binder _) = [binder]
bindingBinders (StgRec pairs) = map fst pairs

allocateTopValue :: Id -> P ValueId
allocateTopValue binder = do
  symbol <- topIdentity binder
  known <- gets topValues
  case Map.lookup symbol known of
    Just _ -> failIdentity ("duplicate top-level value: " <> symbolText symbol)
    Nothing -> do
      identity <- freshValue
      modify' (\current -> current { topValues = Map.insert symbol identity (topValues current) })
      pure identity

requireTopValue :: Id -> P ValueId
requireTopValue binder = do
  symbol <- topIdentity binder
  gets (Map.lookup symbol . topValues) >>= maybe
    (failIdentity ("missing top-level value allocation: " <> symbolText symbol)) pure

topIdentity :: Id -> P SymbolIdentity
topIdentity binder = gets (\st -> lookupVarEnv (topSymbols st) binder) >>= maybe
  (pure (idSymbol (topIdentityNamespace binder) binder)) pure

-- GHC uniques can be reused by binders in disjoint RHS scopes. Each lexical
-- binder gets a fresh wire ID, while the VarEnv tracks only the current scope.
bindValue :: Id -> P ValueId
bindValue binder = do
  identity <- freshValue
  modify' (\current -> current { values = extendVarEnv (values current) binder identity })
  pure identity

freshValue :: P ValueId
freshValue = do
  identity <- ValueId <$> gets nextValue
  modify' (\current -> current { nextValue = nextValue current + 1 })
  pure identity

bindJoin :: Id -> CgStgRhs -> P JoinId
bindJoin binder rhs = do
  parameterReps <- joinArgumentReps binder rhs
  identity <- freshJoin
  modify' (\current -> current { joins = extendVarEnv (joins current) binder (identity, parameterReps) })
  pure identity

joinArgumentReps :: Id -> CgStgRhs -> P [RuntimeRep]
joinArgumentReps _ (StgRhsClosure _ _ JumpedTo parameters _ _) =
  concat <$> mapM (argumentRepsForType . varType) parameters
joinArgumentReps binder _ = failShape
  ("let-no-escape binding lacks JumpedTo form: " <> symbolText (idSymbol "join" binder))

freshJoin :: P JoinId
freshJoin = do
  identity <- JoinId <$> gets nextJoin
  modify' (\current -> current { nextJoin = nextJoin current + 1 })
  pure identity

withScope :: P a -> P a
withScope action = do
  savedValues <- gets values
  savedJoins <- gets joins
  savedEntryArities <- gets entryArities
  result <- action
  modify' (\current -> current
    { values = savedValues, joins = savedJoins
    , entryArities = savedEntryArities })
  pure result

internGlobal :: Id -> P GlobalId
internGlobal binder = do
  names <- gets topSymbols
  scope <- gets topScope
  let mapped = lookupVarEnv names binder
      explicitImport = maybe False (importsResolvedTop scope) mapped
  if explicitImport then internExternalGlobal binder
  else if not (isExternalName (varName binder)) then
    lift (Left (UnboundPreparedInternal
      (Text.pack (occNameString (nameOccName (varName binder))))))
  else case nameModule_maybe (varName binder) of
      Nothing -> lift (Left (InvalidPreparedIdentity
        ("global has no defining module: "
          <> Text.pack (occNameString (nameOccName (varName binder))))))
      Just module_ -> do
        let symbol = idSymbol "value" binder
        generations <- gets retainedGenerations
        -- A retained-generation symbol is an executable import even when its
        -- defining module is compiled alongside this one as a home module:
        -- the retained check comes first, and is never inferred from module
        -- membership.
        if Map.member symbol generations
          then internExternalGlobal binder
          else do
            homes <- gets homeModules
            if homeKey module_ `Set.member` homes
              then lift (Left (MissingPreparedTop symbol))
              else internExternalGlobal binder
  where
    homeKey module_ =
      (Text.pack (unitString (moduleUnit module_)),
       Text.pack (moduleNameString (moduleName module_)))
    internExternalGlobal externalBinder = do
      known <- gets globals
      case lookupVarEnv known externalBinder of
        Just identity -> pure identity
        Nothing -> do
          reps <- case (typePrimRep_maybe (varType externalBinder), importedIdLFInfo externalBinder) of
            (Nothing, LFThunk{}) -> do
              bottomingThunk <- deadEndApplicationSaturated externalBinder []
              if bottomingThunk
                then pure [LiftedRefRep]
                else repsForType (varType externalBinder)
            _ -> repsForType (varType externalBinder)
          rep <- case reps of
            [] -> pure VoidRep
            [single] -> pure single
            _ -> failRepresentation "global value has more than one representation component"
          (entry, evaluated) <- importedEntry externalBinder
          signature <- traverse internSignature entry
          next <- gets nextGlobal
          generations <- gets retainedGenerations
          names <- gets topSymbols
          purpose <- gets projectionPurpose
          let identity = GlobalId next
              symbol = fromMaybe (idSymbol "value" externalBinder)
                (lookupVarEnv names externalBinder)
              retainedGeneration = case purpose of
                OriginalHomeProduct _ isHome
                  | Just owner <- nameModule_maybe (varName externalBinder)
                  , not (isHome owner) -> Nothing
                _ -> Map.lookup symbol generations
              declaration = GlobalDecl symbol rep signature evaluated
                retainedGeneration
          modify' (\current -> current
            { globals = extendVarEnv (globals current) externalBinder identity
            , nextGlobal = next + 1
            , globalDecls = globalDecls current |> declaration })
          pure identity

internSignature :: Signature -> P SignatureId
internSignature signature = do
  let key = (signatureArguments signature, signatureResults signature)
  known <- gets signatureIndex
  case Map.lookup key known of
    Just identity -> pure identity
    Nothing -> do
      next <- gets nextSignature
      let identity = SignatureId next
      modify' (\current -> current
        { nextSignature = next + 1
        , signatures = signatures current |> signature
        , signatureIndex = Map.insert key identity (signatureIndex current) })
      pure identity

-- One GHC representation query owns both physical declaration fields and
-- source-indexed carrier metadata. Equality proofs have no PrimRep; retained
-- dictionaries and unpacked/split fields cannot silently shift a site index.
constructorFieldRepresentations :: DataCon -> Maybe [(Type, [GHC.PrimRep])]
constructorFieldRepresentations constructor = traverse field (dataConRepArgTys constructor)
  where field (Scaled _ ty) = (ty,) <$> typePrimRep_maybe ty

constructorSourceFieldProjection :: DataCon -> Maybe [(Type, Type)]
constructorSourceFieldProjection constructor = do
  represented <- constructorFieldRepresentations constructor
  let fields = filter (not . null . snd) represented
      originals = [ty | Scaled _ ty <- dataConOrigArgTys constructor]
  if length originals == length fields && all ((== 1) . length . snd) fields
      && and (zipWith eqType originals (map fst fields))
    then Just (zip originals (map fst fields))
    else Nothing

constructorDeclaration :: DataCon -> P (IssuedConstructor, ConstructorDecl)
constructorDeclaration con = do
  represented <- maybe (failRepresentation "runtime-polymorphic constructor field representation")
    pure (constructorFieldRepresentations con)
  reps <- concat <$> traverse (traverse projectRep . snd) represented
  -- GHC expands strictness along with representation arguments: a strict
  -- unboxed tuple does not make its lifted components strict. Resolve all
  -- representations first, before calling the fixed-representation helper.
  let marks = map isMarkedStrict (dataConRuntimeRepStrictness con)
  if length marks /= length reps
    then failRepresentation "constructor runtime strictness/representation arity mismatch"
    else pure ()
  let fieldStrictness = zipWith (\strict rep -> strict || isUnboxed rep) marks reps
  resultReps <- repsForType (dataConOrigResTy con)
  resultRep <- case resultReps of
    [rep@LiftedRefRep] -> pure rep
    [rep@UnliftedRefRep] -> pure rep
    _ -> failRepresentation "heap constructor lacks a managed result representation"
  layout <- layoutFor reps
  tag <- checkedWord32 "constructor tag" (dataConTag con)
  familySize <- checkedWord32 "constructor family size" (GHC.tyConFamilySize (dataConTyCon con))
  family <- resolveProjectedTypeEvidence (dataConTyCon con)
  issued <- lift (either (Left . ConstructorIdentityIssuanceFailure) Right (issueConstructorWithFamily family con))
  pure (issued, ConstructorDecl
        (issuedConstructorIdentity issued)
        resultRep reps fieldStrictness layout tag familySize
        (issuedConstructorHostId issued))
 where
  isUnboxed LiftedRefRep = False
  isUnboxed UnliftedRefRep = False
  isUnboxed _ = True

validateConstructorEvidence :: [DataCon] -> P ()
validateConstructorEvidence = validateConstructorActions . map internConstructor

validateConstructorActions :: [P ConstructorId] -> P ()
validateConstructorActions = mapM_ validateOne
 where
  validateOne action = do
    attempted <- tryRepresentation action
    case attempted of
      Right _ -> pure ()
      Left (InvalidPreparedLayout _) -> pure ()
      Left (InvalidPreparedRepresentation _) -> pure ()
      Left failure -> lift (Left failure)

internConstructor :: DataCon -> P ConstructorId
internConstructor con = do
  -- Validate each incoming GHC declaration before nominal reuse: equal names
  -- and uniques do not prove equal physical declarations or layout authority.
  checked <- constructorDeclaration con
  internCheckedConstructor checked

-- Physical evidence is issued before nominal reuse. Only an exact plan-owned
-- occurrence may bypass rebuilding it; STG callers still use internConstructor.
internCheckedConstructor :: (IssuedConstructor, ConstructorDecl) -> P ConstructorId
internCheckedConstructor (issued, declaration) = do
  known <- gets constructorIndex
  let nominal = constructorIdentity declaration
      hostId = constructorHostId declaration
  hosts <- gets constructorHostIndex
  case Map.lookup hostId hosts of
    Just previous | previous /= nominal ->
      failShape "distinct constructor identities share one runtime host id"
    _ -> pure ()
  case Map.lookup nominal known of
    Nothing -> do
      next <- gets nextConstructor
      let identity = ConstructorId next
      modify' (\current -> current
        { nextConstructor = next + 1
        , constructors = constructors current |> (issued, identity)
        , constructorDecls = constructorDecls current |> declaration
        , constructorHostIndex = Map.insert hostId nominal (constructorHostIndex current)
        , constructorIndex = Map.insert nominal (identity, declaration) (constructorIndex current) })
      pure identity
    Just (identity, existing)
      | existing == declaration -> pure identity
      | otherwise -> failConstructorConflict existing declaration

failConstructorConflict :: ConstructorDecl -> ConstructorDecl -> P a
failConstructorConflict existing incoming =
  lift . Left . InvalidPreparedIdentity $
    "distinct GHC provenance for nominal constructor "
      <> symbolText (constructorSymbol (constructorIdentity incoming))
      <> " has conflicting physical declarations before publication; existing="
      <> Text.pack (show existing)
      <> ", incoming=" <> Text.pack (show incoming)

checkedWord32 :: Text -> Int -> P Word32
checkedWord32 label value
  | value < 0 = failRepresentation (label <> " is negative")
  | toInteger value > toInteger (maxBound :: Word32) =
      failRepresentation (label <> " exceeds u32")
  | otherwise = pure (fromIntegral value)

internOperation :: StgOp -> SignatureId -> P OperationId
internOperation op signature = do
  operationSignature <- signatureForId signature
  pinnedTextUnit <- gets textUnit
  operationIdentity <- case op of
    StgPrimOp GetCurrentCCSOp
      | operationSignature == Signature [LiftedRefRep, VoidRep] (Returns [AddressRep]) ->
          pure (Schema.CapabilityIdentity "ghc:getCurrentCCS")
    StgPrimOp primop -> pure (Schema.PrimOpIdentity
      (Text.pack (occNameString (primOpOcc primop))))
    -- ghc-internal's rounding helper is an external C implementation, not an
    -- interface body. Preserve its exact target and convention; native
    -- admission independently checks the same signature before lowering it.
    StgFCallOp (Foreign.CCall (Foreign.CCallSpec
      (Foreign.StaticTarget _ label _ _) Foreign.CCallConv _)) _
      | unpackFS label == "rintDouble"
      , operationSignature == Signature [FloatRep 64] (Returns [FloatRep 64])
          || operationSignature == Signature [FloatRep 64, VoidRep]
              (Returns [FloatRep 64]) ->
          pure (Schema.IntrinsicIdentity "rintDouble" Schema.CCall)
    -- GHC.CString's c_strlen is a ghc-prim foreign import with no Haskell body.
    StgFCallOp (Foreign.CCall (Foreign.CCallSpec
      (Foreign.StaticTarget _ label (Just unit) _) Foreign.CCallConv Foreign.PlayRisky)) _
      | unpackFS label == "strlen"
      , unitString unit == "ghc-prim"
      , operationSignature == Signature [AddressRep, VoidRep] (Returns [IntRep 64]) ->
          pure (Schema.IntrinsicIdentity "strlen" Schema.CCall)
    -- ghc-bignum keeps these final integer-to-Double conversions in C. Their
    -- ABI is fixed by the pinned GHC, and native lowering delegates to the
    -- existing tidepool-bignum implementation rather than loading package code.
    StgFCallOp (Foreign.CCall (Foreign.CCallSpec
      (Foreign.StaticTarget _ label (Just unit) _) Foreign.CCallConv Foreign.PlayRisky)) _
      | unitString unit == "ghc-bignum"
      , Just arguments <- lookup (unpackFS label)
          [ ("__int_encodeDouble", [IntRep 64, IntRep 64, VoidRep])
          , ("__word_encodeDouble", [WordRep 64, IntRep 64, VoidRep])
          ]
      , operationSignature == Signature arguments (Returns [FloatRep 64]) ->
          pure (Schema.IntrinsicIdentity (Text.pack (unpackFS label)) Schema.CCall)
    -- ghc-internal's Float/Double classifiers are exact C leaves. Keep the
    -- package and ABI evidence in the catalog so same-named user calls cannot
    -- acquire native lowering by occurrence-name coincidence.
    StgFCallOp (Foreign.CCall (Foreign.CCallSpec
      (Foreign.StaticTarget _ label (Just unit) _) Foreign.CCallConv Foreign.PlayRisky)) _
      | unitString unit == "ghc-internal"
      , Just arguments <- lookup (unpackFS label)
          [ ("isFloatNaN", [FloatRep 32, VoidRep])
          , ("isFloatInfinite", [FloatRep 32, VoidRep])
          , ("isFloatNegativeZero", [FloatRep 32, VoidRep])
          , ("isDoubleNaN", [FloatRep 64, VoidRep])
          , ("isDoubleInfinite", [FloatRep 64, VoidRep])
          , ("isDoubleNegativeZero", [FloatRep 64, VoidRep])
          , ("isFloatDenormalized", [FloatRep 32, VoidRep])
          , ("isFloatFinite", [FloatRep 32, VoidRep])
          , ("isDoubleDenormalized", [FloatRep 64, VoidRep])
          , ("isDoubleFinite", [FloatRep 64, VoidRep])
          ]
      , operationSignature == Signature arguments (Returns [IntRep 64]) ->
          pure (Schema.IntrinsicIdentity (Text.pack (unpackFS label)) Schema.CCall)
    -- text's byte kernels are C implementations with no Haskell body. The
    -- compiler-resolved provider unit and each kernel's exact ABI jointly
    -- authorize it; the table is the whole admitted set.
    StgFCallOp (Foreign.CCall (Foreign.CCallSpec
      (Foreign.StaticTarget _ label (Just unit) _) Foreign.CCallConv Foreign.PlayRisky)) _
      | pinnedTextUnit == Just (TextUnitAuthority unit)
      , Just expected <- lookup (unpackFS label) textKernels
      , operationSignature == expected ->
          pure (Schema.IntrinsicIdentity (Text.pack (unpackFS label)) Schema.CCall)
    -- Fingerprinting is on the ordinary exception/Typeable path. These C
    -- leaves retain their pinned ABI and execute against authenticated byte
    -- storage; they are not deferred stack capabilities.
    StgFCallOp (Foreign.CCall (Foreign.CCallSpec
      (Foreign.StaticTarget _ label (Just unit) _) Foreign.CCallConv Foreign.PlayRisky)) _
      | unitString unit == "ghc-internal"
      , Just arguments <- lookup (unpackFS label)
          [ ("__hsbase_MD5Init", [AddressRep, VoidRep])
          , ("__hsbase_MD5Update", [AddressRep, AddressRep, IntRep 32, VoidRep])
          , ("__hsbase_MD5Final", [AddressRep, AddressRep, VoidRep])
          ]
      , operationSignature == Signature arguments (Returns []) ->
          pure (Schema.IntrinsicIdentity (Text.pack (unpackFS label)) Schema.CCall)
    StgPrimCallOp (PrimCall label unit)
      | unitString unit == "ghc-internal"
      , unpackFS label == "stg_cloneMyStackzh"
      , operationSignature == Signature [VoidRep] (Returns [UnliftedRefRep]) ->
          pure (Schema.CapabilityIdentity "ghc:cloneMyStack")
      | unitString unit == "ghc-internal"
      , unpackFS label == "stg_decodeStackzh"
      , operationSignature == Signature [UnliftedRefRep, VoidRep] (Returns [UnliftedRefRep]) ->
          pure (Schema.CapabilityIdentity "ghc:decodeStack")
    StgFCallOp (Foreign.CCall (Foreign.CCallSpec
      (Foreign.StaticTarget _ label (Just unit) _) Foreign.CCallConv Foreign.PlaySafe)) _
      | unitString unit == "ghc-internal"
      , unpackFS label == "lookupIPE"
      , operationSignature == Signature [AddressRep, AddressRep, VoidRep] (Returns [WordRep 8]) ->
          pure (Schema.CapabilityIdentity "ghc:lookupIPE")
    StgPrimCallOp call -> lift . Left $
      UnsupportedPrimitiveCall (Text.pack (showSDocUnsafe (ppr call))) operationSignature
    StgFCallOp call _ -> lift . Left $
      UnsupportedForeignCall (Text.pack (showSDocUnsafe (ppr call))) operationSignature
  internSyntheticOperation operationIdentity signature

internSyntheticOperation :: Schema.OperationIdentity -> SignatureId -> P OperationId
internSyntheticOperation operationIdentity signature = do
  -- Interned signature IDs are canonical; validate the reference before reuse.
  _ <- signatureForId signature
  known <- gets operations
  let key = (operationIdentity, signature)
  case Map.lookup key known of
    Just identity -> pure identity
    Nothing -> do
      next <- gets nextOperation
      let identity = OperationId next
          declaration = OperationDecl operationIdentity signature
      modify' (\current -> current
        { nextOperation = next + 1
        , operations = Map.insert key identity (operations current)
        , operationDecls = operationDecls current |> declaration })
      pure identity

signatureForId :: SignatureId -> P Signature
signatureForId (SignatureId index) = do
  known <- gets signatures
  case Seq.lookup (fromIntegral index) known of
    Just signature -> pure signature
    Nothing -> failIdentity "operation refers to an unknown signature"

signatureFor :: [Id] -> ResultContract -> P Signature
signatureFor args result = Signature <$> (concat <$> mapM (argumentRepsForType . varType) args) <*> pure result

-- Imported LF information is authoritative. In its absence GHC uses positive
-- representation arity as function evidence, but never guesses a thunk from
-- zero arity. A CAF returning a function has a zero-argument entry, not all the
-- arrows in the returned function's type.
--
-- `importedIdLFInfo` is partial for GHC's wired-in unused-argument descriptor.
-- Such a zero-width argument is projected directly as Void and never reaches
-- internGlobal, so this query remains restricted to genuine imported entries.
importedEntry :: Id -> P (Maybe Signature, Bool)
importedEntry binder = case importedIdLFInfo binder of
  LFReEntrant _ arity _ _ -> do
    (arguments, result) <- splitRepArguments arity (varType binder)
    signature <- Signature arguments <$> resultContractFor binder arity result
    pure (Just signature, True)
  LFThunk{} -> do
    signature <- Signature [] <$> resultContractFor binder 0 (varType binder)
    pure (Just signature, False)
  LFCon{} -> pure (Nothing, True)
  LFUnlifted -> pure (Nothing, True)
  LFUnknown{} -> pure (Nothing, False)
  LFLetNoEscape -> failShape "imported join has no heap/global entry"

signatureForArgs :: [StgArg] -> Type -> P Signature
signatureForArgs args result = Signature <$> (concat <$> mapM argReps args) <*> (Returns <$> repsForType result)
  where
    argReps (StgVarArg binder) = argumentRepsForType (varType binder)
    argReps (StgLitArg literal) = argumentRepsForType (literalType literal)

-- The STG context, not the callee's source type, says what this application
-- must produce. Arguments retain their actual unarised representations while
-- the enclosing RHS, join, or case supplies the demanded result group.
signatureForApplication :: [StgArg] -> ResultContract -> P Signature
signatureForApplication args demandedResult = Signature
  <$> (concat <$> mapM argReps args) <*> demandedResultForApplication
  where
    demandedResultForApplication = case demandedResult of
      Returns reps -> pure (Returns reps)
      CallerResult -> pure CallerResult
      NoSuccess -> failShape "demanded NoSuccess lacks callee evidence"
    argReps (StgVarArg binder) = argumentRepsForType (varType binder)
    argReps (StgLitArg literal) = argumentRepsForType (literalType literal)

-- Imported LF arity is expressed in GHC's callable representation view. Only
-- imported entries need this source-type traversal; STG application sites use
-- their actual arguments plus an already-threaded demanded result instead.
splitRepArguments :: Int -> Type -> P ([RuntimeRep], Type)
splitRepArguments 0 ty = pure ([], ty)
splitRepArguments supplied ty = case unwrapType ty of
  FunTy _ _ argument result -> do
    reps <- argumentRepsForType argument
    if supplied < length reps
      then failRepresentation "application splits an unarised source argument"
      else do
        (remaining, finalResult) <- splitRepArguments (supplied - length reps) result
        pure (reps <> remaining, finalResult)
  _ -> failRepresentation "application exceeds its GHC function type"

-- Void positions count toward semantic saturation even though they have no
-- register or payload component after unarisation.
argumentRepsForType :: Type -> P [RuntimeRep]
argumentRepsForType ty = do
  reps <- repsForType ty
  pure (if null reps then [VoidRep] else reps)

repsForType :: Type -> P [RuntimeRep]
repsForType ty = maybe (failRepresentation "runtime-polymorphic representation")
  (mapM projectRep) (typePrimRep_maybe ty)

resultContractFor :: Id -> Int -> Type -> P ResultContract
resultContractFor binder actual ty
  | isDeadEndId binder = do
      threshold <- demandRepThreshold binder
      if actual >= threshold then pure NoSuccess else returning
  | otherwise = returning
  where
    -- A callable body can inherit the caller's concrete result convention.
    -- Zero-arity closures have no call boundary at which to instantiate it.
    returning
      | actual > 0, Nothing <- typePrimRep_maybe ty = pure CallerResult
      | otherwise = Returns <$> repsForType ty

signatureForArgsNoSuccess :: [StgArg] -> P Signature
signatureForArgsNoSuccess args = Signature <$> (concat <$> mapM argReps args) <*> pure NoSuccess
  where
    argReps (StgVarArg binder) = argumentRepsForType (varType binder)
    argReps (StgLitArg literal) = argumentRepsForType (literalType literal)

-- Demand signatures count source arguments. Convert those arguments through
-- the binder type so an unboxed tuple contributes all payload reps and a
-- zero-width argument contributes one Void slot.
demandRepThreshold :: Id -> P Int
demandRepThreshold binder = sourceArgumentRepSlots sourceArity (varType binder)
  where
    sourceArity = length (fst (splitDmdSig (idDmdSig binder)))

sourceArgumentRepSlots :: Int -> Type -> P Int
sourceArgumentRepSlots 0 _ = pure 0
sourceArgumentRepSlots remaining ty = case unwrapType ty of
  FunTy _ _ argument result -> do
    reps <- argumentRepsForType argument
    rest <- sourceArgumentRepSlots (remaining - 1) result
    pure (length reps + rest)
  _ -> failRepresentation "demand signature exceeds function type"

-- Bottoming evidence belongs to an entered call, not to a partial application
-- of a bottoming function. Local entries come from the actual prepared-STG
-- closure parameter list; only external entries use their imported LF arity.
deadEndApplicationSaturated :: Id -> [StgArg] -> P Bool
deadEndApplicationSaturated function args
  | not (isDeadEndId function) = pure False
  | otherwise = do
      threshold <- demandRepThreshold function
      actual <- knownEntryArity function
      pure (maybe False (\entry -> entry >= threshold && length args >= entry) actual)

knownEntryArity :: Id -> P (Maybe Int)
knownEntryArity function = do
  local <- gets (\st -> lookupVarEnv (entryArities st) function)
  case local of
    Just arity -> pure (Just arity)
    Nothing
      | isExternalName (varName function) -> pure (importedEntryArity function)
      | otherwise -> pure Nothing

importedEntryArity :: Id -> Maybe Int
importedEntryArity binder = case importedIdLFInfo binder of
  LFReEntrant _ arity _ _ -> Just arity
  LFThunk{} -> Just 0
  LFCon{} -> Nothing
  LFUnlifted -> Nothing
  LFUnknown{} -> Nothing
  LFLetNoEscape -> Nothing

projectRep :: GHC.PrimRep -> P RuntimeRep
projectRep (GHC.BoxedRep (Just GHC.Lifted)) = pure LiftedRefRep
projectRep (GHC.BoxedRep (Just GHC.Unlifted)) = pure UnliftedRefRep
projectRep (GHC.BoxedRep Nothing) = failRepresentation "runtime-polymorphic boxed representation"
projectRep GHC.AddrRep = pure AddressRep
projectRep GHC.IntRep = targetWidth IntRep
projectRep GHC.WordRep = targetWidth WordRep
projectRep GHC.Int8Rep = pure (IntRep 8)
projectRep GHC.Word8Rep = pure (WordRep 8)
projectRep GHC.Int16Rep = pure (IntRep 16)
projectRep GHC.Word16Rep = pure (WordRep 16)
projectRep GHC.Int32Rep = pure (IntRep 32)
projectRep GHC.Word32Rep = pure (WordRep 32)
projectRep GHC.Int64Rep = pure (IntRep 64)
projectRep GHC.Word64Rep = pure (WordRep 64)
projectRep GHC.FloatRep = pure (FloatRep 32)
projectRep GHC.DoubleRep = pure (FloatRep 64)
projectRep GHC.VecRep{} = failRepresentation "vector representation"

targetWidth :: (Word8 -> RuntimeRep) -> P RuntimeRep
targetWidth constructor = constructor . targetWordWidth <$> gets target

layoutFor :: [RuntimeRep] -> P CheckedLayout
layoutFor reps = do
  machine <- gets target
  let stored = filter (/= VoidRep) reps
  (fields, end, alignment) <- foldM (place machine) ([], 0, 1) stored
  pure (CheckedLayout fields alignment (alignUp end alignment) (map isRoot stored))
  where
    place machine (fields, cursor, greatest) rep = do
      size <- repBytes machine rep
      let alignment = max 1 size; offset = alignUp cursor alignment
      pure (fields <> [FieldLayout rep offset], offset + size, max greatest alignment)
    isRoot LiftedRefRep = True
    isRoot UnliftedRefRep = True
    isRoot _ = False

repBytes :: TargetDescriptor -> RuntimeRep -> P Word32
repBytes machine rep = width $ case rep of
  VoidRep -> 0
  LiftedRefRep -> targetPointerWidth machine
  UnliftedRefRep -> targetPointerWidth machine
  AddressRep -> targetPointerWidth machine
  IntRep bits -> bits
  WordRep bits -> bits
  FloatRep bits -> bits
  where
    width 0 = pure 0
    width bits | bits `mod` 8 == 0 = pure (fromIntegral bits `div` 8)
    width _ = failLayout "non-byte runtime width"

alignUp :: Word32 -> Word32 -> Word32
alignUp value alignment = ((value + alignment - 1) `div` alignment) * alignment

-- | Unarise splits multi-representation rubbish and removes zero-width rubbish.
-- Both TYPE and CONSTRAINT use the same resolved physical representation; no
-- GHC kind/type needs to cross the execution boundary.
projectLiteralAtom :: Literal -> P Atom
projectLiteralAtom (LitRubbish _ runtimeRep) =
  case runtimeRepPrimRep_maybe runtimeRep of
    Just [rep] -> Rubbish <$> projectRep rep
    Just _ -> failRepresentation "rubbish literal was not unarised to one component"
    Nothing -> failRepresentation "runtime-polymorphic rubbish literal"
projectLiteralAtom literal = Scalar <$> projectLiteral literal

projectLiteral :: Literal -> P ScalarLiteral
projectLiteral literal = case literal of
  LitChar character -> do
    machine <- gets target
    let bits = targetWordWidth machine
    pure (WordLiteral bits (integerBytes bits (fromIntegral (fromEnum character))))
  LitString bytes -> pure (BytesLiteral bytes)
  LitNumber kind value -> numeric kind value
  LitFloat value -> pure (FloatLiteral 32 (wordBytes 4 (fromIntegral (castFloatToWord32 (fromRational value)))))
  LitDouble value -> pure (FloatLiteral 64 (wordBytes 8 (castDoubleToWord64 (fromRational value))))
  LitNullAddr -> pure NullAddressLiteral
  LitRubbish{} -> failShape "rubbish literal cannot be an alternative pattern"
  LitLabel{} -> failShape "relocatable label literal"
  where
    numeric LitNumBigNat _ = failShape "BigNat literal"
    numeric kind value = do
      machine <- gets target
      let (signed, bits) = case kind of
            LitNumInt -> (True, targetWordWidth machine)
            LitNumInt8 -> (True, 8); LitNumInt16 -> (True, 16)
            LitNumInt32 -> (True, 32); LitNumInt64 -> (True, 64)
            LitNumWord -> (False, targetWordWidth machine)
            LitNumWord8 -> (False, 8); LitNumWord16 -> (False, 16)
            LitNumWord32 -> (False, 32); LitNumWord64 -> (False, 64)
          bytes = integerBytes bits value
      pure (if signed then IntLiteral bits bytes else WordLiteral bits bytes)

integerBytes :: Word8 -> Integer -> BS.ByteString
integerBytes bits value = BS.pack
  [ fromIntegral (normalized `shiftR` (byte * 8))
  | byte <- reverse [0 .. fromIntegral bits `div` 8 - 1] ]
  where normalized = value `mod` (2 ^ bits)

wordBytes :: Int -> Word64 -> BS.ByteString
wordBytes count value = BS.pack
  [ fromIntegral (value `shiftR` (byte * 8)) | byte <- reverse [0 .. count - 1] ]

preparedRootIdentity :: Id -> SymbolIdentity
preparedRootIdentity = idSymbol "value"

idSymbol :: Text -> Id -> SymbolIdentity
idSymbol namespace = nameSymbol namespace . varName

idSymbolFor :: Module -> Text -> Id -> SymbolIdentity
idSymbolFor fallback namespace binder = nameSymbolFor fallback namespace (varName binder)

topIdentityNamespace :: Id -> Text
topIdentityNamespace binder
  | isExternalName (varName binder) = "value"
  | otherwise = "local"

nameSymbol :: Text -> Name -> SymbolIdentity
nameSymbol namespace = nameSymbolWithFallback Nothing namespace

nameSymbolFor :: Module -> Text -> Name -> SymbolIdentity
nameSymbolFor fallback namespace = nameSymbolWithFallback (Just fallback) namespace

symbolText :: SymbolIdentity -> Text
symbolText symbol = case symbolRecordParent symbol of
  Nothing -> symbolUnit symbol <> ":" <> symbolModule symbol <> ":"
    <> symbolNamespace symbol <> ":" <> symbolOccurrence symbol
  Just parent -> symbolUnit symbol <> ":" <> symbolModule symbol <> ":"
    <> symbolNamespace symbol <> ":" <> parent <> ":" <> symbolOccurrence symbol

failShape :: Text -> P a
failShape = lift . Left . UnsupportedPreparedShape
failIdentity :: Text -> P a
failIdentity = lift . Left . InvalidPreparedIdentity
failRepresentation :: Text -> P a
failRepresentation = lift . Left . InvalidPreparedRepresentation
failLayout :: Text -> P a
failLayout = lift . Left . InvalidPreparedLayout

resolveProjectedTypeIdentity :: GHC.TyCon -> P TypeIdentity
resolveProjectedTypeIdentity tc = resolvedTypeIdentity <$> resolveProjectedTypeEvidence tc

resolveProjectedTypeEvidence :: GHC.TyCon -> P ResolvedTypeIdentity
resolveProjectedTypeEvidence tc = do
  known <- gets typeIdentityCache
  case Map.lookup (GHC.tyConName tc) known of
    Just identity -> pure identity
    Nothing -> do
      resolver <- gets identityResolver
      identity <- lift (either (Left . ConstructorIdentityIssuanceFailure) Right (resolveTypeIdentityEvidence resolver tc))
      modify' $ \current -> current
        { typeIdentityCache = Map.insert (GHC.tyConName tc) identity (typeIdentityCache current)
        , originalTypeUses = case projectionPurpose current of
            ExecutableTarget -> originalTypeUses current
            OriginalHomeProduct{} ->
              let observation = OriginalTypeUse tc (resolvedTypeIdentity identity)
                  prior = originalTypeUses current
              in observation `seq` prior `seq` (observation : prior) }
      pure identity

withIdentityResolver :: IdentityResolver -> P a -> P a
withIdentityResolver resolver action = do
  prior <- gets identityResolver
  cache <- gets typeIdentityCache
  modify' (\current -> current { identityResolver = resolver, typeIdentityCache = Map.empty })
  result <- action
  modify' (\current -> current { identityResolver = prior, typeIdentityCache = cache })
  pure result
