{-# LANGUAGE GADTs #-}
{-# LANGUAGE OverloadedStrings #-}

module Main (main, tests) where

import Tidepool.RequestCompletion (finishCompletion)

import Test.QuickCheck qualified as QC
import CompilerExecutionTest (compilerExecutionTests)
import RecoveryEntryScopeTest (entryScopeTests)
import Tidepool.PreparedStg.Internal (PreparedModule(..))
import Tidepool.Test.Runner (TestTree, runTests, testCase, testGroup)

import Control.Exception (bracket, evaluate, finally, try)
import Control.Monad ((>=>), forM, forM_, unless, when)
import Control.Monad.IO.Class (liftIO)
import Data.List (stripPrefix)
import Data.List.NonEmpty qualified as NE
import Data.ByteString qualified as BS
import Tidepool.CborEncode (encodeMetadata)
import Data.Maybe (isJust, isNothing)
import Data.IORef (IORef, newIORef, readIORef, writeIORef, modifyIORef')
import System.Mem.StableName (makeStableName)
import System.Mem (performGC)
import System.Mem.Weak (Weak, mkWeakPtr, deRefWeak)
import GHC.Utils.TmpFs (TmpFs, initTmpFs)
import Data.Map.Strict qualified as Map
import Data.Set qualified as Set
import Data.Text qualified as Text
import GHC
import GHC.Data.Maybe qualified as MaybeErr
import GHC.Driver.Env (HscEnv(..), hsc_HPT)
import GHC.Unit.Home.ModInfo (lookupHpt)
import Tidepool.ConstructorIdentity (IdentityResolver, ResolverCensus(..), censusIssuedResolvers, TypeIdentityFailure(..), unionIdentityResolvers, captureIdentityResolver, resolveTypeIdentity, issueConstructor, issuedDataCon, issuedConstructorIdentity, issuedConstructorHostId)
import Tidepool.FinalizedModule (newFinalizedModule)
import GHC.Driver.Main (hscTidy)
import GHC.Unit.Module.ModGuts (cg_binds)
import GHC.Driver.Session (updOptLevel, targetProfile)
import GHC.Core.DataCon (promoteDataCon, dataConName, dataConTyCon, dataConOrigArgTys)
import GHC.Core.Type (splitForAllTyCoVars, splitFunTys, splitTyConApp_maybe)
import GHC.Core.TyCo.FVs (tyCoVarsOfType)
import GHC.Types.Var.Set (isEmptyVarSet)
import GHC.Core.TyCo.Rep (scaledThing)
import GHC.Core.TyCon (tyConDataCons, tyConName)
import GHC.Types.TypeEnv (typeEnvTyCons)
import GHC.Unit.Module.ModDetails (md_types)
import GHC.Unit.Module.ModIface (mi_extra_decls)
import GHC.Unit.Home.ModInfo (HomeModInfo(..))
import GHC.Iface.Binary (writeBinIface, TraceBinIFace(..), CompressionIFace(..))
import GHC.Iface.Load (readIface)
import Tidepool.ExtractUtil (getLibdir, shaHex)
import Tidepool.ArtifactBytes (artifactBytes, artifactSha256, artifactDigestBytes)
import Tidepool.Metadata (DCMeta(..), metadataForConstructors)
import GHC.Builtin.Types (intTy, boolTy)
import GHC.Core (Bind(..), Expr(..), CoreBind)
import GHC.Types.Id (mkVanillaGlobal, setIdType, isDataConWorkId_maybe)
import GHC.StgToCmm.Closure (importedIdLFInfo)
import GHC.StgToCmm.Types (LambdaFormInfo(..))
import GHC.Types.Name (nameOccName, nameModule_maybe)
import GHC.Types.Name (mkSystemName)
import GHC.Types.Name.Occurrence (occNameString)
import GHC.Types.Name.Occurrence (mkVarOcc)
import GHC.Types.Unique (mkUnique, getKey)
import GHC.Types.Var (varName, varUnique, varType)
import GHC.Unit.Types (unitString, GenWithIsBoot(..), mkModule, stringToUnit)
import GHC.Unit.Module.Location (ml_hi_file, ml_dyn_hi_file)
import GHC.Unit.Finder (addModuleToFinder, initFinderCache)
import Language.Haskell.Syntax.ImpExp (IsBootInterface(..))
import GHC.Types.Unique.Set (elementOfUniqSet, nonDetEltsUniqSet, sizeUniqSet)
import GHC.Stg.Syntax qualified as Stg
import System.Directory (createDirectoryIfMissing, getCurrentDirectory, removeFile, removePathForcibly, copyFile)
import System.Environment (setEnv)
import System.IO (openTempFile, stderr, hClose, hFlush, hPutStr, hSeek, hGetContents, SeekMode(..))
import GHC.IO.Handle (hDuplicate, hDuplicateTo)
import System.Exit (ExitCode(..))
import System.FilePath ((</>))
import System.Process (proc, readCreateProcessWithExitCode)
import Tidepool.StageNativeInventory (emptyOriginalExternalDemand)
import Tidepool.ExecutionProjection qualified as Projection
import Tidepool.ExecutionProjection
  ( ProjectionContext(..), ProjectionError(..), preparedTopIdentities, preparedTopIdentityBindings
  , prepareProjection, prepareProjectionWithReachability, prepareComponentProjectionWithReachability, projectSelected
  , projectPreparedPackageProjection, attachPreparedPackageDemand, packageTargetProgram, packageTargetGroups
  , projectPreparedPackageGroups, projectedPackageEncoding, projectedPackageDefiningVersion, projectedPackageInterfaceSha256
  , projectPreparedTarget, projectPreparedModuleProducts, preparedModuleProductConstructors, preparedModuleReachFacts, preparedSeedUniques
  , admitReachFacts, emptyPreparedReachability, reachedUniques, admittedTops
  , PreparedReachUpdate(..), updatePreparedReachability
  , preparedTargetReferences, preparedRootIdentity, resolveTextPackageUnit )
import Tidepool.ExecutionEncode (projectedGroupEncodingInput, projectedGroupEncodingBytes)
import Tidepool.ExecutionSchema
  ( Architecture(..), Endianness(..), Group(..), HeapBinding(..)
  , GlobalDecl(..), HeapRhs(..), SymbolIdentity(..), ConstructorIdentity(..), TypeIdentity(..), TypeVersion(..), TargetDescriptor(..)
  , TopBinding(..), WireProgram(..), ProjectedGroup(..), ProjectedGroupBody(..), ConstructorDecl(..) )
import Tidepool.FatIface
  ( newFatIfaceCache, newOwnerInterfaceCache, lookupFatIfaceComponents
  , FatIfaceComponentLookup(..), fatSelectionComponents
  , readPackageInterface, readCapturedDefiningInterface, lookupFatIfaceExact, FatIfaceLookup(..), FatIfaceMissing(..)
  , OwnerInterfaceContext, ownerInterfaceModIface, lookupOwnerInterface, cacheOwnerInterface
  , mergeOwnerInterfaceSnapshots, evictOwnerInterfaceMatching, sameOwnerInterfaceContext
  , freezeOwnerInterfaceCache, restrictOwnerInterfaceSnapshot, thawOwnerInterfaceCache )
import Tidepool.PreparedRecovery
  ( RecoveryFailure(..), RecoveredClosure(..), extendRecoveryDemand
  , RecoveryPublicationFailure(..), requirePreparedRecoveryPublication
  , recoverPreparedClosure, newPreparedRecovery, newPreparedRecoveryWithPackageRoots, newPreparedRecoveryWithDemand
  , newPackageExpansionWork, emptyPackageExpansions, freezePackageExpansions, rebasePackageExpansions
  , newPreparedRecoveryWithDemandAndReuse, preparedRecoveryClosure, growPreparedRecovery )
import Tidepool.CompilerExecution (withCompilerExecutor, compilerExecutionGrant)
import Tidepool.CertifiedProducts (resolvePackageGlobal)
import Tidepool.PreparedStg
  ( PreparedCoverage(..), pmModule, pmIdentityResolver, pmCoverage, pmBindings, pmSiteRejections, RecoveredModuleFailure(..)
  , newPreparedBodyCache, freezePreparedBodyCache, restrictPreparedBodySnapshot, thawPreparedBodyCache
  , PackagePreparationContext, newPackagePreparationContext, newPreparedComponentUnitsPreparerWithPackages, PackagePreparationFailure(..)
  , mergePreparedBodySnapshots, packagePreparedBodySnapshot
  , prepareModule, acquirePreparedModule, runPreparedModuleTask
  , prepareRecoveredBodies, newPreparedComponentUnitsPreparer, runPreparedComponentTask, preparedComponentModules
  , preparedComponentUnitRows, preparedUnitReferences, preparedUnitModule, samePreparedUnit
  , preparedExpectedEntry, capturePreparedPackageInterfaces )
import Tidepool.PreparedSites (SiteRejection(..))
import Tidepool.Timing (timeSection)

assert :: Bool -> String -> IO ()
assert ok message = unless ok (ioError (userError message))

main :: IO ()
main = runTests tests

tests :: TestTree
tests = testGroup "test-prepared-stg"
  [ compilerExecutionTests
  , entryScopeTests
  , testCase "indexed home seeds agree with full-scan and graph histories" seedIndexProperty
  , testCase "component histories agree with complete reachability recomputation" reachHistoryProperty
  , testCase "overlapping recovery demand retains every sibling" assertOverlapDemand
  , testCase "duplicate and subset recovery demand do not invalidate selection" assertRepeatedDemand
  , testCase "resolver census observes demanded indices without forcing wired-in custody" resolverCensusRegression
  , testCase "declaration ABI identities survive source edits and retained interfaces" declarationAbiIdentityRegression
  , testCase "prepared identity resolver stays with acquisition across a later compile" preparedIdentityResolverCaptureRegression
  , testCase "homonymous real compiler units preserve closure and refuse host alias" homonymousUnitProperty
  , testCase "package expansion rechecks dependencies, root types and live units" packageExpansionAuthority
  , testCase "standalone package groups ignore consuming entry and auxiliary roots" packageGroupContextIsolation
  , testCase "auxiliary answer evidence distinguishes polymorphic results and concrete roots" auxiliaryAnswerEvidence
  , testCase "package recovery refuses a foreign compiler NameCache" packageRecoveryUniverseIsolation
  , testCase "compiled original recovery and reachability closure" scenario
  ]

-- Both environments come from the actual GHC boot owner. A package context
-- issued by the first must not enter preparation under the second NameCache.
packageRecoveryUniverseIsolation :: IO ()
packageRecoveryUniverseIsolation = do
  libdir <- getLibdir
  packages <- runGhc (Just libdir) $ do
    environment <- getSession
    liftIO (newPackagePreparationContext environment)
  runGhc (Just libdir) $ do
    environment <- getSession
    liftIO $ do
      owners <- newOwnerInterfaceCache
      bodies <- newPreparedBodyCache
      outcome <- try $ do
        _ <- newPreparedComponentUnitsPreparerWithPackages packages environment owners bodies
        pure ()
      case outcome of
        Left PackagePreparationNameCacheMismatch -> pure ()
        Left other -> fail ("foreign package preparation failed at the wrong boundary: " ++ show other)
        Right () -> fail "package preparation accepted a different actual compiler NameCache"

-- Real interfaces provide the identity oracle; counts do not manufacture
-- declarations or weaken their conflicting-ABI refusal.
-- An unused resolver outlives the compiling lane. Referencing a lazy HOME
-- projection must not keep its scratch directory or hooks alive.
{-# NOINLINE captureDormantResolver #-}
captureDormantResolver :: HscEnv -> IO (IdentityResolver, Weak TmpFs)
captureDormantResolver env = do
  tmp <- initTmpFs >>= evaluate
  witness <- mkWeakPtr tmp Nothing
  resolver <- captureIdentityResolver env {hsc_tmpfs = tmp} Nothing
  pure (resolver, witness)

resolverCensusRegression :: IO ()
resolverCensusRegression = bracket scratch removePathForcibly $ \directory -> do
  libdir <- getLibdir
  let require = either (fail . show) pure
  captures <- forM ["Base","Arity"] $ \variant -> do
    let work = directory </> variant
        source = work </> "Probe.hs"
    createDirectoryIfMissing True work
    copyFile ("test-prepared-stg/declaration-abi/IdentityProbe" ++ variant ++ ".hs") source
    copyFile "test-prepared-stg/declaration-abi/IdentityReexport.hs" (work </> "IdentityReexport.hs")
    runGhc (Just libdir) $ do
      flags <- getSessionDynFlags
      _ <- setSessionDynFlags (updOptLevel 0 flags)
        { importPaths = [work], backend = noBackend, ghcLink = NoLink }
      target <- guessTarget source Nothing Nothing
      setTargets [target]
      load LoadAllTargets >>= \case
        Failed -> liftIO (fail "resolver census fixture failed to compile")
        Succeeded -> pure ()
      env <- getSession
      summary <- getModSummary (mkModuleName "Probe")
      home <- maybe (liftIO (fail "resolver census fixture lacks its actual HOME")) pure
        (lookupHpt (hsc_HPT env) (mkModuleName "Probe"))
      liftIO $ do
        let iface = hm_iface home
        tc <- case [tc | tc <- typeEnvTyCons (md_types (hm_details home)),
            occNameString (nameOccName (tyConName tc)) == "Private"] of
          [tc] -> pure tc
          _ -> fail "resolver census fixture lost its private family"
        dc <- case tyConDataCons tc of
          con : _ -> pure con
          [] -> fail "resolver census family lacks constructors"
        (dormant, weakScratch) <- captureDormantResolver env
        performGC >> performGC
        heldScratch <- isJust <$> deRefWeak weakScratch
        assert (not heldScratch) "dormant identity resolver retained its request scratch"
        fresh <- captureIdentityResolver env (Just iface)
        issued <- require (issueConstructor fresh dc)
        awakened <- require (issueConstructor dormant dc)
        assert (issuedConstructorIdentity awakened == issuedConstructorIdentity issued)
          "releasing the task lost the captured HOME declaration"
        one <- censusIssuedResolvers [issued]
        repeated <- censusIssuedResolvers (replicate 16 issued)
        assert (resolverReferences one == 1 && resolverUnobservedReferences one == 0
            && resolverObservedIndices one == 1 && resolverIndexedOwners one > 0
            && resolverDemandedOwnerRows one == 1 && resolverDemandedAlternatives one == 1
            && resolverDistinctDemandedInterfaces one == 1
            && repeated == one {resolverReferences=16})
          ("repeated resolver census lost physical sharing: " ++ show (one,repeated))
        duplicate <- require (issueConstructor (unionIdentityResolvers [fresh,fresh]) dc)
        duplicated <- censusIssuedResolvers [duplicate]
        assert (duplicated == one {resolverDemandedAlternatives=2})
          ("equal interface alternatives were conflated: " ++ show duplicated)
        writeBinIface (targetProfile (hsc_dflags env)) QuietBinIFace NormalCompression
          (ml_hi_file (ms_location summary)) iface
        decoded <- readIface (hsc_dflags env) (hsc_NC env)
          (mi_module iface) (ml_hi_file (ms_location summary)) >>= \case
            MaybeErr.Failed _ -> fail "resolver census could not decode its actual interface"
            MaybeErr.Succeeded value -> pure value
        retained <- captureIdentityResolver env (Just decoded)
        second <- require (issueConstructor retained dc)
        assert (issuedConstructorIdentity second == issuedConstructorIdentity issued)
          "resolver census decoded control changed semantic identity"
        decodedOnly <- censusIssuedResolvers [second]
        separate <- censusIssuedResolvers [issued,second]
        assert (resolverReferences separate == 2 && resolverUnobservedReferences separate == 0
            && resolverObservedIndices separate == 2
            && resolverIndexedOwners separate == resolverIndexedOwners one
              + resolverIndexedOwners decodedOnly
            && resolverDemandedOwnerRows separate == 2
            && resolverDemandedAlternatives separate == 2
            && resolverDistinctDemandedInterfaces separate == 2)
          ("independent decoded interfaces were conflated: " ++ show separate)
        pure (fresh,tc,issued)
  case captures of
    [(first,tc,firstIssued),(second,_,secondIssued)] -> do
      assert (issuedConstructorIdentity firstIssued /= issuedConstructorIdentity secondIssued)
        "resolver census conflict fixture did not change its actual declaration ABI"
      case resolveTypeIdentity (unionIdentityResolvers [first,second]) tc of
        Left (AmbiguousTypeDeclarationHash _ versions) | length versions == 2 -> pure ()
        other -> fail ("resolver census control lost conflicting ABI refusal: " ++ show other)
      distinct <- censusIssuedResolvers [firstIssued,secondIssued]
      assert (resolverObservedIndices distinct == 2 && resolverDistinctDemandedInterfaces distinct == 2)
        "separately valid conflicting issuers lost distinct physical custody"
    _ -> fail "resolver census fixture lost a variant"
  wired <- case splitTyConApp_maybe boolTy of
    Just (tc,_) -> traverse (require . issueConstructor
      (error "wired-in census forced an undemanded resolver")) (tyConDataCons tc)
    Nothing -> fail "wired-in census control lacks Bool"
  unobserved <- censusIssuedResolvers wired
  assert (resolverReferences unobserved == 2 && resolverUnobservedReferences unobserved == 2
      && resolverObservedIndices unobserved == 0 && resolverIndexedOwners unobserved == 0
      && resolverDemandedOwnerRows unobserved == 0 && resolverDemandedAlternatives unobserved == 0
      && resolverDistinctDemandedInterfaces unobserved == 0)
    ("wired-in resolver custody was fabricated: " ++ show unobserved)
 where
  scratch = do
    (path, handle) <- openTempFile "/tmp" "resolver-census"
    hClose handle
    removeFile path
    createDirectoryIfMissing True path
    pure path

-- Compare the finalized interface with its retained binary. The oracle compares
-- declarations and sibling constructor identities; it never uses whole-interface
-- hashes as type versions.
declarationAbiIdentityRegression :: IO ()
declarationAbiIdentityRegression = bracket scratch removePathForcibly $ \directory -> do
  libdir <- getLibdir
  observations <- forM variants $ \variant -> do
    let work = directory </> variant
        source = work </> "Probe.hs"
    createDirectoryIfMissing True work
    copyFile ("test-prepared-stg/declaration-abi/IdentityProbe" ++ capitalize variant ++ ".hs") source
    copyFile "test-prepared-stg/declaration-abi/IdentityReexport.hs" (work </> "IdentityReexport.hs")
    runGhc (Just libdir) $ do
      flags <- getSessionDynFlags
      _ <- setSessionDynFlags (updOptLevel 0 flags)
        { importPaths = [work], backend = noBackend, ghcLink = NoLink }
      target <- guessTarget source Nothing Nothing
      setTargets [target]
      loaded <- load LoadAllTargets
      case loaded of
        Failed -> fail ("identity variant did not compile: " ++ variant)
        Succeeded -> pure ()
      env <- getSession
      summary <- getModSummary (mkModuleName "Probe")
      home <- maybe (fail "identity variant lacks finalized interface") pure
        (lookupHpt (hsc_HPT env) (mkModuleName "Probe"))
      liftIO $ do
        let iface = hm_iface home
            tycons = typeEnvTyCons (md_types (hm_details home))
            constructors = concatMap tyConDataCons tycons
            demanded = tycons ++ map promoteDataCon constructors
            require = either (fail . show) pure
        fresh <- captureIdentityResolver env (Just iface)
        freshTypes <- require (traverse (resolveTypeIdentity fresh) demanded)
        freshCons <- require (traverse (issueConstructor fresh) constructors)
        writeBinIface (targetProfile (hsc_dflags env)) QuietBinIFace NormalCompression
          (ml_hi_file (ms_location summary)) iface
        retainedResult <- readIface (hsc_dflags env) (hsc_NC env)
          (mi_module iface) (ml_hi_file (ms_location summary))
        retainedIface <- case retainedResult of
          MaybeErr.Failed _ -> fail "retained identity interface could not be read"
          MaybeErr.Succeeded value -> pure value
        retained <- captureIdentityResolver env (Just retainedIface)
        retainedTypes <- require (traverse (resolveTypeIdentity retained) demanded)
        retainedCons <- require (traverse (issueConstructor retained) constructors)
        assert (freshTypes == retainedTypes
            && map issuedConstructorIdentity freshCons == map issuedConstructorIdentity retainedCons
            && map issuedConstructorHostId freshCons == map issuedConstructorHostId retainedCons)
          ("fresh/retained identity disagreement: " ++ variant)
        assert (not (null freshTypes) && not (null freshCons))
          "identity regression selected no compiler declarations"
        imported <- case [con | con <- constructors,
            occNameString (nameOccName (dataConName con)) == "ImportedControls"] of
          [con] -> require (traverse (\field -> case splitTyConApp_maybe (scaledThing field) of
              Just (tc,_) -> resolveTypeIdentity fresh tc
              Nothing -> error "imported control lacks a nominal head") (dataConOrigArgTys con))
          _ -> fail "identity variant lost its imported Text/effect control"
        assert (length imported == 4 && imported !! 0 == imported !! 1)
          "Text reexport changed its exact defining identity"
        assert (symbolModule (typeSymbol (imported !! 0)) == "Data.Text.Internal"
            && symbolModule (typeSymbol (imported !! 2)) == "Control.Monad.Freer.Internal")
          "imported Text/effect identity borrowed the probe's owner"
        let orderingIdentity = imported !! 3
            orderingTyCon = case
              [tc | con <- constructors,
                occNameString (nameOccName (dataConName con)) == "ImportedControls",
                field <- drop 3 (dataConOrigArgTys con),
                Just (tc,_) <- [splitTyConApp_maybe (scaledThing field)]] of
              [tc] -> tc
              _ -> error "imported Ordering control lacks a unique nominal head"
        orderingConstructors <- require (traverse (issueConstructor fresh) (tyConDataCons orderingTyCon))
        orderingRows <- either (fail . show) pure (metadataForConstructors orderingConstructors)
        let orderingRowsOnly = filter
              ((== orderingIdentity) . constructorType . dcmIdentity) orderingRows
        assert (symbolOccurrence (typeSymbol orderingIdentity) == "Ordering"
            && case typeVersion orderingIdentity of GhcAbi _ _ -> True; _ -> False)
          "actual demanded Ordering did not retain its package declaration ABI"
        assert (length orderingRowsOnly == 3
            && Set.fromList (map dcmId orderingRowsOnly)
                == Set.fromList (map issuedConstructorHostId orderingConstructors))
          "actual Ordering constructors did not preserve their issued family in metadata"
        let types = Map.fromList [(symbolOccurrence (typeSymbol identity),identity) | identity <- freshTypes]
            cons = Map.fromList [(symbolOccurrence (constructorSymbol (issuedConstructorIdentity con)),
              (issuedConstructorIdentity con,issuedConstructorHostId con)) | con <- freshCons]
        forM_ freshCons $ \con -> do
          let identity = issuedConstructorIdentity con
          parent <- require (resolveTypeIdentity fresh (dataConTyCon (issuedDataCon con)))
          assert (constructorType identity == parent) "constructor family disagrees with its compiler parent"
        pure (variant,(types,cons,imported))
  let observed variant = maybe (error "missing identity variant") id (lookup variant observations)
      (baseTypes,baseCons,baseImported) = observed "base"
      at name rows = maybe (error ("missing declaration: " ++ show name)) id (Map.lookup name rows)
  forM_ ["comment","unrelated"] $ \variant -> do
    let (types,cons,_) = observed variant
    assert (types == baseTypes && cons == baseCons)
      ("non-ABI source edit changed type/constructor identity: " ++ variant)
  forM_ ["arity","fieldtype"] $ \variant -> do
    let (types,cons,_) = observed variant
    assert (at "Private" types /= at "Private" baseTypes
        && all (\name -> at name cons /= at name baseCons) ["Priv0","Priv1"])
      ("declaration ABI edit preserved a family or sibling constructor identity: " ++ variant)
    forM_ ["Public","TrulyUnused","LeftR","RightR","Newtype","Classy"] $ \name ->
      assert (at name types == at name baseTypes) "unrelated type borrowed another declaration's ABI"
  let (classTypes,classCons,_) = observed "classabi"
  assert (at "Classy" classTypes /= at "Classy" baseTypes
      && at "C:Classy" classCons /= at "C:Classy" baseCons)
    "class method edit preserved dictionary family identity"
  let (familyTypes,familyCons,_) = observed "family"
  forM_ ["Family","R:FamilyInt","Promotion","Proxy"] $ \name ->
    assert (case typeVersion (at name familyTypes) of GhcAbi _ _ -> True; _ -> False)
      "data family or promotion lacks its defining declaration ABI"
  forM_ ["PromoA","PromoB"] $ \name -> do
    let (con,_) = at name familyCons
    assert (typeVersion (at name familyTypes) == typeVersion (constructorType con))
      "promoted constructor identity did not resolve through its actual parent ABI"
  forM_ observations $ \(variant,(_,_,imported)) ->
    assert (imported == baseImported)
      ("source edit changed imported Text/effect identity: " ++ variant)
 where
  variants = ["base","arity","fieldtype","comment","unrelated","classabi","family"]
  capitalize "base" = "Base"
  capitalize "arity" = "Arity"
  capitalize "fieldtype" = "Fieldtype"
  capitalize "comment" = "Comment"
  capitalize "unrelated" = "Unrelated"
  capitalize "classabi" = "Classabi"
  capitalize _ = "Family"
  scratch = do
    (path, handle) <- openTempFile "/tmp" "declaration-abi-identity"
    hClose handle
    removeFile path
    createDirectoryIfMissing True path
    pure path

preparedIdentityResolverCaptureRegression :: IO ()
preparedIdentityResolverCaptureRegression = bracket scratch removePathForcibly $ \directory -> do
  let work = directory </> "workspace"
      source = work </> "Probe.hs"
  createDirectoryIfMissing True work
  copyFile "test-prepared-stg/declaration-abi/IdentityProbeBase.hs" source
  copyFile "test-prepared-stg/declaration-abi/IdentityReexport.hs" (work </> "IdentityReexport.hs")
  libdir <- getLibdir
  runGhc (Just libdir) $ do
    flags <- getSessionDynFlags
    _ <- setSessionDynFlags (updOptLevel 0 flags)
      { importPaths = [work], backend = noBackend, ghcLink = NoLink }
    target <- guessTarget source Nothing Nothing
    setTargets [target]
    firstLoad <- load LoadAllTargets
    case firstLoad of
      Failed -> fail "first declaration-identity source failed to compile"
      Succeeded -> pure ()
    firstEnv <- getSession
    firstSummary <- getModSummary (mkModuleName "Probe")
    firstParsed <- parseModule firstSummary
    firstTyped <- typecheckModule firstParsed
    firstDesugared <- desugarModule firstTyped
    (firstGuts, _) <- liftIO (hscTidy firstEnv (coreModule firstDesugared))
    firstHome <- maybe (fail "first declaration-identity source lacks its home interface") pure
      (lookupHpt (hsc_HPT firstEnv) (mkModuleName "Probe"))
    firstConstructor <- case
        [constructor | tycon <- typeEnvTyCons (md_types (hm_details firstHome))
          , constructor <- tyConDataCons tycon
          , occNameString (nameOccName (dataConName constructor)) == "Priv0"] of
      [constructor] -> pure constructor
      _ -> fail "first declaration-identity source lacks Priv0"
    firstTask <- liftIO (newFinalizedModule firstEnv firstHome firstGuts >>= acquirePreparedModule firstEnv (ms_location firstSummary) mempty)
    liftIO (copyFile "test-prepared-stg/declaration-abi/IdentityProbeArity.hs" source)
    setTargets [target]
    secondLoad <- load LoadAllTargets
    case secondLoad of
      Failed -> fail "changed declaration-identity source failed to compile"
      Succeeded -> pure ()
    secondEnv <- getSession
    secondSummary <- getModSummary (mkModuleName "Probe")
    secondParsed <- parseModule secondSummary
    secondTyped <- typecheckModule secondParsed
    secondDesugared <- desugarModule secondTyped
    (secondGuts, _) <- liftIO (hscTidy secondEnv (coreModule secondDesugared))
    secondHome <- maybe (fail "changed declaration-identity source lacks its home interface") pure
      (lookupHpt (hsc_HPT secondEnv) (mkModuleName "Probe"))
    secondConstructor <- case
        [constructor | tycon <- typeEnvTyCons (md_types (hm_details secondHome))
          , constructor <- tyConDataCons tycon
          , occNameString (nameOccName (dataConName constructor)) == "Priv0"] of
      [constructor] -> pure constructor
      _ -> fail "changed declaration-identity source lacks Priv0"
    secondPrepared <- liftIO (newFinalizedModule secondEnv secondHome secondGuts >>= prepareModule secondEnv (ms_location secondSummary) mempty)
    firstPrepared <- liftIO (runPreparedModuleTask firstTask)
    let issue resolver constructor = either (fail . show) pure (issueConstructor resolver constructor)
    firstIssued <- issue (pmIdentityResolver firstPrepared) firstConstructor
    secondIssued <- issue (pmIdentityResolver secondPrepared) secondConstructor
    liftIO $ assert
      (constructorType (issuedConstructorIdentity firstIssued)
          /= constructorType (issuedConstructorIdentity secondIssued)
        && issuedConstructorHostId firstIssued /= issuedConstructorHostId secondIssued)
      "running a task acquired before the changed compile borrowed its replacement identity resolver"
 where
  scratch = do
    (path, handle) <- openTempFile "/tmp" "prepared-identity-resolver"
    hClose handle
    removeFile path
    createDirectoryIfMissing True path
    pure path

-- Compile each owner independently. Names and constructors come from GHC;
-- the oracle retains the issuing unit instead of reconstructing it from text.
homonymousUnitProperty :: IO ()
homonymousUnitProperty = bracket scratch removePathForcibly $ \directory -> do
  libdir <- getLibdir
  issued <- forM ["unit-one", "unit-two"] $ \unit -> do
    let work = directory </> unit
        source = work </> "Homonymous.hs"
    createDirectoryIfMissing True work
    writeFile source (unlines
      [ "module Homonymous where"
      , "data Ticket = Ticket"
      , "{-# OPAQUE result #-}"
      , "result :: Ticket"
      , "result = Ticket"
      ])
    runGhc (Just libdir) $ do
      flags <- getSessionDynFlags
      initial <- getSession
      (selected, _, _) <- parseDynamicFlags (hsc_logger initial) flags
        (map noLoc ["-this-unit-id", unit])
      _ <- setSessionDynFlags (updOptLevel 0 selected)
        { importPaths = [work], backend = noBackend, ghcLink = NoLink }
      target <- guessTarget source Nothing Nothing
      setTargets [target]
      loaded <- load LoadAllTargets
      case loaded of
        Failed -> fail "homonymous unit compiler failed"
        Succeeded -> pure ()
      env <- getSession
      summary <- getModSummary (mkModuleName "Homonymous")
      parsed <- parseModule summary
      typed <- typecheckModule parsed
      desugared <- desugarModule typed
      (guts, _) <- liftIO $ hscTidy env (coreModule desugared)
      home <- maybe (fail "homonymous original lacks compiler interface") pure
        (lookupHpt (hsc_HPT env) (mkModuleName "Homonymous"))
      prepared <- liftIO $ newFinalizedModule env home guts >>= prepareModule env (ms_location summary) mempty
      let constructors = concatMap tyConDataCons (typeEnvTyCons (md_types (hm_details home)))
          tickets = [con | con <- constructors, occNameString (nameOccName (dataConName con)) == "Ticket"]
      issuedTickets <- either (fail . show) pure (traverse (issueConstructor (pmIdentityResolver prepared)) tickets)
      rows <- either (fail . show) pure (metadataForConstructors issuedTickets)
      liftIO $ assert (length tickets == 1 && moduleUnit (pmModule prepared) == stringToUnit unit)
        "homonymous issuer did not retain the declared unit"
      pure (env, prepared, issuedTickets, rows)
  let modules = [prepared | (_,prepared,_,_) <- issued]
      roots = [SymbolIdentity (Text.pack (unitString (moduleUnit (pmModule prepared))))
          "Homonymous" "value" "result" Nothing | prepared <- modules]
      context selected = ProjectionContext
        { projectionProfile = "exact-unit-history", projectionToolchain = "ghc-9.12.2"
        , projectionTarget = TargetDescriptor X86_64 LittleEndian 64 64 "sysv64" []
        , projectionRetainedGenerations = mempty, projectionCurrentOriginals = mempty
        , projectionEntry = head selected, projectionAuxiliaryRoots = tail selected
        , projectionFormattingAuthority = Nothing, projectionTimeAuthority = Nothing
        , projectionJsonAuthority = Nothing, projectionTextUnit = Nothing }
      ticketRows = [[row | row <- rows, dcmName row == "Ticket"] | (_,_,_,rows) <- issued]
  assert (roots !! 0 /= roots !! 1) "independent units collapsed their exact root identity"
  let issuedSymbols = [[dcmIdentity row | row <- rows] | rows <- ticketRows]
  assert (map (map (symbolUnit . constructorSymbol)) issuedSymbols == [["unit-one"],["unit-two"]])
    "metadata dropped the actual independently issued GHC units"
  assert (issuedSymbols !! 0 /= issuedSymbols !! 1)
    "metadata collapsed full nominal constructor identity"
  let encoded = [encodeMetadata rows False Nothing [] | rows <- ticketRows]
  assert (encoded !! 0 /= encoded !! 1)
    "metadata wire erased the independently issued unit distinction"
  assert (all ((== BS.pack [0x54,0x50,0x4c,0x52,0,6,0,0]) . BS.take 8) encoded)
    "actual constructor producer emitted an obsolete metadata format"
  let hostIds = [[dcmId row | row <- rows] | rows <- ticketRows]
      aliases = [[dcmQualName row | row <- rows] | rows <- ticketRows]
  assert (hostIds !! 0 /= hostIds !! 1 && aliases !! 0 == aliases !! 1)
    "homonymous exact owners failed to coexist behind the same display alias"
  forM_ [issued, reverse issued] $ \ordered -> do
    let constructors = concat [cons | (_,_,cons,_) <- ordered]
    rows <- either (fail . show) pure (metadataForConstructors constructors)
    assert (length [row | row <- rows, dcmName row == "Ticket"] == 2)
      "homonymous constructor metadata lost one exact owner"
    projected <- either (fail . show) pure (preparedModuleProductConstructors
      (projectPreparedModuleProducts (context roots) [prepared | (_,prepared,_,_) <- ordered]))
    assert (Set.fromList (map issuedConstructorIdentity constructors)
        `Set.isSubsetOf` Set.fromList (map issuedConstructorIdentity projected))
      "homonymous original products lost an exact constructor owner"
  let (env,_,_,_) = head issued
      history choices = do
        cache <- newFatIfaceCache
        owners <- newOwnerInterfaceCache
        bodies <- newPreparedBodyCache
        forM_ choices $ \choice -> do
          let selected = [root | (index,root) <- zip [0 :: Int ..] roots, index `elem` choice]
              ctx = context selected
          closure <- recoverPreparedClosure env cache owners bodies ctx modules
          assert (null (closureFailures closure)) "homonymous recovery failed before exact reachability"
          let identities = preparedTopIdentityBindings modules
              tops = [(identity,binder) | prepared <- modules, (binding,_) <- pmBindings prepared
                , binder <- Projection.topBinders binding
                , Just identity <- [Map.lookup (varName binder) identities], identity `elem` roots]
              observed = Set.fromList [identity | (identity,binder) <- tops
                , varUnique binder `elementOfUniqSet` reachedUniques (closureReachability closure)]
          assert (observed == Set.fromList selected)
            "recovery demand aliased a same-spelling root from another unit"
  result <- QC.quickCheckWithResult QC.stdArgs { QC.maxSuccess=120, QC.maxSize=16 }
    (QC.checkCoverage $ QC.forAllShrink
      (QC.listOf1 (QC.elements [[0],[1],[0,1],[1,0]]))
      (QC.shrinkList (const [])) $ \choices ->
        QC.cover 15 (any (== [0]) choices) "first unit only" $
        QC.cover 15 (any (== [1]) choices) "second unit only" $
        QC.cover 15 (any ((== 2) . length) choices) "both units" $
        QC.cover 10 (or (zipWith (/=) choices (drop 1 choices))) "selection switch" $
        QC.cover 5 (or (zipWith (==) choices (drop 1 choices))) "retry" $
        QC.counterexample (show choices) (QC.ioProperty (history choices >> pure True)))
  unless (QC.isSuccess result) (fail "homonymous unit histories diverged")
  where
    scratch = do
      (path, handle) <- openTempFile "/tmp" "homonymous-unit-history"
      hClose handle
      removeFile path
      createDirectoryIfMissing True path
      pure path

-- Effects come from the full-scan model, never from the incremental result.
-- Repeat admitted facts through the production owners, including discovery.
-- Count repeated attempts separately so constructor coverage cannot stand in
-- for admissions, removals or newly reachable demand.
data HistoryEffect
  = NewAdmission | ReplacementRemoval | NewlyReached | NewlyReferenced
  | DuplicateAdmission | DuplicateRoot | NoStateChange | EmptySelection
  deriving (Eq, Ord, Show)

recordHistoryEffects :: IORef (Int, Map.Map HistoryEffect Int) -> ([HistoryEffect], Bool) -> IO Bool
recordHistoryEffects totals (effects, correct) = do
  modifyIORef' totals $ \(cases, counts) ->
    (cases + 1, foldr (\effect -> Map.insertWith (+) effect 1) counts effects)
  pure correct

reportHistoryEffects :: String -> IORef (Int, Map.Map HistoryEffect Int) -> IO ()
reportHistoryEffects label totals = do
  (cases, counts) <- readIORef totals
  putStrLn (label ++ " effects: callbacks=" ++ show cases ++ " " ++ show (Map.toAscList counts))

coverHistoryEffects :: [HistoryEffect] -> QC.Property -> QC.Property
coverHistoryEffects effects property = foldr
  (\effect -> QC.cover 20 (effect `elem` effects) (show effect)) property
  [NewAdmission, ReplacementRemoval, NewlyReached, DuplicateAdmission,
    DuplicateRoot, NoStateChange, EmptySelection]

-- Query and graph histories retain real GHC binders; only demand and the
-- adjacency relation vary. The oracle rescans home identities and walks the
-- complete current graph independently of both production indexes.
data SeedOperation
  = SelectHomeSeeds Int [Int]
  | AddPackageSeed Int
  | AdmitSeedFact Int [Int]
  | ReplaceSeedFacts [(Int, [Int])]
  deriving Show

verifySeedIndexHistories :: ProjectionContext -> [PreparedModule] -> [Id] -> IO ()
verifySeedIndexHistories base home packageIds = do
  totals <- newIORef (0, Map.empty)
  let index = Projection.prepareHomeIndex home
      issued = preparedTopIdentityBindings home
      identifiers = concatMap (take 3 . concatMap (Projection.topBinders . fst) . pmBindings) home
      identities = [issued Map.! varName binder | binder <- identifiers]
      missing = (head identities) { symbolOccurrence = "absent-seed-root" }
      roots = identities ++ [missing]
      nodes = identifiers ++ packageIds
      node n = nodes !! n
      query entry auxiliary = base
        { projectionEntry = roots !! entry
        , projectionAuxiliaryRoots = map (roots !!) auxiliary }
      keys uniques = Set.fromList (map getKey (nonDetEltsUniqSet uniques))
      facts rows = [[(node n, map (varUnique . node) edges)
        | (n, edges) <- Map.toAscList rows]]
      fullReach rows seeds = walk Set.empty seeds
        where
          edges = Map.fromList [(getKey (varUnique (node n)), map (getKey . varUnique . node) refs)
            | (n, refs) <- Map.toList rows]
          walk seen [] = seen
          walk seen (n:pending)
            | n `Set.member` seen = walk seen pending
            | otherwise = walk (Set.insert n seen) (Map.findWithDefault [] n edges ++ pending)
      initialContext = query 0 []
      initialReach = admitReachFacts
        (nonDetEltsUniqSet (Projection.indexedPreparedSeedUniques initialContext index))
        [] emptyPreparedReachability
      history mutate = walk Map.empty initialContext [] initialReach
        where
          walk _ _ _ _ [] = ([], True)
          walk rows context packages carried (operation:rest) =
            let (nextRows, nextContext, nextPackages, update) = case operation of
                  SelectHomeSeeds entry auxiliary ->
                    (rows, query entry auxiliary, [], ReplacePreparedFacts (facts rows))
                  AddPackageSeed n -> (rows, context, n:packages, AdmitPreparedFacts [])
                  AdmitSeedFact n refs -> case Map.lookup n rows of
                    Just original -> (rows, context, packages,
                      AdmitPreparedFacts (facts (Map.singleton n original)))
                    Nothing -> (Map.insert n refs rows, context, packages,
                      AdmitPreparedFacts (facts (Map.singleton n refs)))
                  ReplaceSeedFacts incoming -> let replaced = Map.fromList incoming
                    in (replaced, context, packages, ReplacePreparedFacts (facts replaced))
                indexed = Projection.indexedPreparedSeedUniques nextContext index
                scanned = preparedSeedUniques nextContext home
                packageSeeds = map (varUnique . (packageIds !!)) nextPackages
                selected = case operation of
                  AdmitSeedFact{} -> []
                  _ -> nonDetEltsUniqSet indexed ++ if mutate then [] else packageSeeds
                actual = Projection.preparedReachabilityAfter (updatePreparedReachability selected update carried)
                beforeSeeds = keys (preparedSeedUniques context home) `Set.union`
                  Set.fromList [getKey (varUnique (packageIds !! n)) | n <- packages]
                afterSeeds = keys scanned `Set.union` Set.fromList (map getKey packageSeeds)
                beforeReach = fullReach rows (Set.toList beforeSeeds)
                afterReach = fullReach nextRows (Set.toList afterSeeds)
                effects = [NewAdmission | AdmitSeedFact{} <- [operation],
                    not (Map.keysSet nextRows `Set.isSubsetOf` Map.keysSet rows)]
                  ++ [ReplacementRemoval | ReplaceSeedFacts{} <- [operation],
                    not (Map.keysSet rows `Set.isSubsetOf` Map.keysSet nextRows)]
                  ++ [NewlyReached | not (afterReach `Set.isSubsetOf` beforeReach)]
                  ++ [DuplicateAdmission | AdmitSeedFact n _ <- [operation], Map.member n rows]
                  ++ [DuplicateRoot | AddPackageSeed n <- [operation], n `elem` packages]
                  ++ [NoStateChange | rows == nextRows && beforeSeeds == afterSeeds]
                  ++ [EmptySelection | Map.null nextRows]
                (later, valid) = walk nextRows nextContext nextPackages actual rest
                correct = keys indexed == keys scanned
                  && keys (reachedUniques actual) == afterReach
                  && keys (admittedTops actual) == Set.fromList
                    [getKey (varUnique (node n)) | n <- Map.keys nextRows]
            in (effects ++ later, correct && valid)
      vertex = QC.chooseInt (0, length nodes - 1)
      root = QC.frequency [(1, pure (length roots - 1)), (3, QC.chooseInt (0, length roots - 2))]
      operations = QC.listOf $ QC.frequency
        [(3, do entry <- root; aux <- QC.listOf root
                duplicate <- QC.arbitrary
                pure (SelectHomeSeeds entry (if duplicate then entry:aux else aux)))
        ,(2, AddPackageSeed <$> QC.chooseInt (0, length packageIds - 1))
        ,(4, AdmitSeedFact <$> vertex <*> QC.listOf vertex)
        ,(2, ReplaceSeedFacts <$> QC.listOf ((,) <$> vertex <*> QC.listOf vertex))]
      shrinkOperation operation = case operation of
        SelectHomeSeeds entry auxiliary -> [SelectHomeSeeds e aux | (e, aux) <- QC.shrink (entry, auxiliary)]
        AddPackageSeed n -> map AddPackageSeed (QC.shrink n)
        AdmitSeedFact n edges -> [AdmitSeedFact smaller refs | (smaller, refs) <- QC.shrink (n, edges)]
        ReplaceSeedFacts rows -> map ReplaceSeedFacts (QC.shrink rows)
  assert (not (null identities) && not (null packageIds)) "seed history lacks issued roots"
  -- A package seed may precede its definition. Admitting the definition
  -- must discover the outgoing edge without resubmitting any root.
  let calibration = [SelectHomeSeeds (length roots - 1) [], AddPackageSeed 0,
        AdmitSeedFact (length identifiers) [0]]
  assert (snd (history False calibration) && not (snd (history True calibration)))
    "dropping direct package seeds escaped the independent seed/graph oracle"
  result <- QC.quickCheckWithResult QC.stdArgs { QC.maxSuccess = 160, QC.maxSize = 32 }
    (QC.checkCoverage $ QC.forAllShrink operations (QC.shrinkList shrinkOperation) $ \steps ->
      QC.cover 20 (any (\case SelectHomeSeeds{} -> True; _ -> False) steps) "entry and auxiliary queries" $
      QC.cover 20 (any (\case AddPackageSeed{} -> True; _ -> False) steps) "package root growth" $
      QC.cover 20 (any (\case AdmitSeedFact{} -> True; _ -> False) steps) "fact admission" $
      QC.cover 20 (any (\case ReplaceSeedFacts{} -> True; _ -> False) steps) "site replacement" $
      QC.cover 10 (any (\case SelectHomeSeeds e aux -> e `elem` aux || length aux /= Set.size (Set.fromList aux); _ -> False) steps) "duplicate roots" $
      QC.cover 10 (any (\case SelectHomeSeeds e aux -> length roots - 1 `elem` (e:aux); _ -> False) steps) "absent roots" $
      let guided = [SelectHomeSeeds 0 [], ReplaceSeedFacts [], AdmitSeedFact 0 [length identifiers]
            , AdmitSeedFact 0 [], AddPackageSeed 0, AddPackageSeed 0
            , ReplaceSeedFacts [], AdmitSeedFact 0 [], SelectHomeSeeds (length roots - 1) []]
          (prefix, suffix) = splitAt (length steps `div` 2) steps
          actualSteps = prefix ++ guided ++ suffix
          observed@(effects, _) = history False actualSteps
      in coverHistoryEffects effects $
        QC.counterexample (show actualSteps) (QC.ioProperty (recordHistoryEffects totals observed)))
  reportHistoryEffects "seed history" totals
  unless (QC.isSuccess result) (fail "indexed seed histories diverged from full recomputation")

seedIndexProperty :: IO ()
seedIndexProperty = bracket scratch removePathForcibly $ \directory -> do
  let source = directory </> "SeedHome.hs"
      count = 2048 :: Int
  writeFile source (unlines ("module SeedHome where" : concat
    [["f" ++ show n ++ " :: Int -> Int", "f" ++ show n ++ " x = x"] | n <- [0 .. count - 1]]))
  libdir <- getLibdir
  runGhc (Just libdir) $ do
    flags <- getSessionDynFlags
    _ <- setSessionDynFlags (updOptLevel 0 flags)
      { importPaths = [directory], backend = noBackend, ghcLink = NoLink }
    target <- guessTarget source Nothing Nothing
    setTargets [target]
    load LoadAllTargets >>= \case Failed -> fail "seed fixture failed to compile"; Succeeded -> pure ()
    env <- getSession
    summary <- getModSummary (mkModuleName "SeedHome")
    parsed <- parseModule summary
    typed <- typecheckModule parsed
    desugared <- desugarModule typed
    (guts, _) <- liftIO $ hscTidy env (coreModule desugared)
    original <- maybe (fail "seed fixture lacks original interface") pure
      (lookupHpt (hsc_HPT env) (mkModuleName "SeedHome"))
    prepared <- liftIO $ newFinalizedModule env original guts >>= prepareModule env (ms_location summary) mempty
    let home = [prepared]
        identities = either (error . show) id (preparedTopIdentities home)
        entry = head identities
        context = ProjectionContext "seed-index" "ghc-9.12.2"
          (TargetDescriptor X86_64 LittleEndian 64 64 "sysv64" []) mempty mempty entry []
          Nothing Nothing Nothing Nothing
        queries = [context { projectionEntry = identities !! (n `mod` length identities)
          , projectionAuxiliaryRoots = [identities !! ((n + 7) `mod` length identities)] }
          | n <- [0 .. 511 :: Int]]
        observe seeds = evaluate (sum [sizeUniqSet (seeds query) | query <- queries])
    setContext [IIDecl (simpleImportDecl (mkModuleName "Prelude"))]
    names <- parseName "id"
    package <- case NE.toList names of
      [name] -> lookupName name >>= \case
        Just (AnId identifier) -> pure identifier
        _ -> fail "seed fixture lacks genuine package id"
      _ -> fail "seed fixture id is ambiguous"
    liftIO $ do
      assert (length identities >= count) "seed benchmark lost its declared home census"
      verifySeedIndexHistories context home [package]
      verifyStrictReachBenchmark context home package
      (scanned, scanMs) <- timeSection (observe (\query -> preparedSeedUniques query home))
      (indexed, indexMs) <- timeSection $ do
        let index = Projection.prepareHomeIndex home
        observe (\query -> Projection.indexedPreparedSeedUniques query index)
      assert (scanned == indexed) "seed benchmark changed selected uniques"
      putStrLn ("seed-index A/B: home-tops=" ++ show (length identities)
        ++ " queries=" ++ show (length queries) ++ " checksum=" ++ show scanned
        ++ " full-scan-ms=" ++ show scanMs ++ " indexed-including-issuance-ms=" ++ show indexMs)
  where
    scratch = do
      (path, handle) <- openTempFile "/tmp" "seed-index-property"
      hClose handle
      removeFile path
      createDirectoryIfMissing True path
      pure path

-- The same issued binders drive both modes. Each round admits one graph
-- vertex; its successor is first reached as a bare reference. Final reached,
-- admitted and emitted-reference results are fully consumed in both timings.
verifyStrictReachBenchmark :: ProjectionContext -> [PreparedModule] -> Id -> IO ()
verifyStrictReachBenchmark context home package = do
  let units = take 2048
        [ (prepared { preparedBindings = [binding] }, first)
        | prepared <- home, binding@(top, _) <- pmBindings prepared
        , first:_ <- [Projection.topBinders top] ]
      root = varUnique (snd (head units))
      successor = map (Just . varUnique . snd) (drop 1 units) ++ [Nothing]
      steps = zip units successor
      reference = Projection.ReferenceFact package (preparedRootIdentity package)
      run probe = walk emptyPreparedReachability Projection.emptyPreparedReferenceWorklist Map.empty steps
        where
          walk reached _ emitted [] = do
            let observations =
                  ( Set.fromList (map getKey (nonDetEltsUniqSet (reachedUniques reached)))
                  , Set.fromList (map getKey (nonDetEltsUniqSet (admittedTops reached)))
                  , Map.keysSet emitted )
            _ <- evaluate (let (seen, tops, names) = observations
              in sum (Set.toList seen) + sum (Set.toList tops) + fromIntegral (Set.size names))
            pure observations
          walk reached ledger emitted (((prepared, binder), next):remaining) = do
            advanced <- evaluate (updatePreparedReachability [root]
              (AdmitPreparedFacts [[(binder, maybe [] pure next)]]) reached)
            let nextReach = Projection.preparedReachabilityAfter advanced
            when probe $ do
              _ <- evaluate (sizeUniqSet (reachedUniques nextReach))
              _ <- evaluate (sizeUniqSet (admittedTops nextReach))
              pure ()
            let (frontier, nextLedger) = Projection.discoverPreparedReferences context advanced
                  [(prepared, Map.singleton (getKey (varUnique binder)) [reference])] ledger
                nextEmitted = Map.union emitted (Map.fromList [(varName ref, ref) | ref <- frontier])
            _ <- evaluate (length frontier)
            walk nextReach nextLedger nextEmitted remaining
  _ <- run False
  (probed, probeMs) <- timeSection (run True)
  (strict, strictMs) <- timeSection (run False)
  (strictAgain, strictAgainMs) <- timeSection (run False)
  (probedAgain, probeAgainMs) <- timeSection (run True)
  assert (probed == strict && strict == strictAgain && strictAgain == probedAgain) "cardinality forcing changed consumed closure or references"
  let (seen, tops, names) = strict
  assert (Set.size seen == length units && Set.size tops == length units
    && names == Set.singleton (varName package)) "strict benchmark lacked its declared graph or external demand"
  putStrLn ("reach-update A/B: rounds=" ++ show (length units)
    ++ " reached=" ++ show (Set.size seen) ++ " admitted=" ++ show (Set.size tops)
    ++ " external=" ++ show (Set.size names) ++ " cardinality-probes-ms=" ++ show [probeMs, probeAgainMs]
    ++ " strict-updates-ms=" ++ show [strictMs, strictAgainMs])

-- Both members share a recovery group. A generation cuts precisely the
-- selected member's body while the original first binder still names the group.
verifyRecursiveMemberCut :: ProjectionContext -> PreparedModule -> IO ()
verifyRecursiveMemberCut context prepared = do
  let name = occNameString . nameOccName . varName
      marker binder = if name binder == "takeFirst" then "fst" else "snd"
      groups = [map fst pairs | (Stg.StgTopLifted (Stg.StgRec pairs), _) <- pmBindings prepared
               , Set.fromList (map (name . fst) pairs) == Set.fromList ["takeFirst", "takeSecond"]]
  (first, second) <- case groups of
    [[a,b]] -> pure (a,b)
    _ -> fail "missing mutually recursive source binders"
  let observations selected = do
        let (references, reach) = Projection.preparedModuleRecoveryFacts selected prepared
        group <- maybe (fail "recursive group lost its first binder key") pure
          (Map.lookup (getKey (varUnique first)) references)
        firstEdges <- maybe (fail "missing first recursive top") pure (lookup first reach)
        secondEdges <- maybe (fail "missing second recursive top") pure (lookup second reach)
        pure (Set.fromList [name binder | fact <- group, let binder = Projection.referenceBinder fact
                            , name binder `elem` ["fst","snd"]], firstEdges, secondEdges)
  (whole, firstEdges, secondEdges) <- observations context
  assert (whole == Set.fromList ["fst","snd"] && varUnique second `elem` firstEdges
    && varUnique first `elem` secondEdges) "uncut recursive group lacks its distinct dependencies"
  (remaining, cutEdges, siblingEdges) <- observations
    (context { projectionRetainedGenerations = Map.singleton (preparedRootIdentity first) 11 })
  assert (remaining == Set.singleton (marker second) && null cutEdges && siblingEdges == secondEdges)
    "retaining the first recursive binder changed the sibling or leaked the retained body"

  -- Compare the admitted HOME view against full module fact extraction.
  -- A fully imported group must still define every member. Cutting just
  -- the first member must preserve the group's second outgoing edge.
  let index = Projection.prepareHomeIndex [prepared]
      names = Projection.indexedHomeNames index
      keys = Set.fromList . map getKey . nonDetEltsUniqSet
      markers binders = Set.fromList [name binder | binder <- binders, name binder `elem` ["fst","snd"]]
  forM_ [[], [first], [first,second]] $ \imports -> do
    let selected = context
          { projectionEntry = names Map.! varName second
          , projectionCurrentOriginals = Map.restrictKeys names (Set.fromList (map varName imports)) }
        (_,_,baseline,ledger) = Projection.homeRecoveryBasis (Projection.prepareHomeSelection selected index)
        seeds = nonDetEltsUniqSet (Projection.indexedPreparedSeedUniques selected index)
        advance = updatePreparedReachability seeds (AdmitPreparedFacts []) baseline
        actual = Projection.preparedReachabilityAfter advance
        expected = admitReachFacts (nonDetEltsUniqSet (preparedSeedUniques selected [prepared]))
          [preparedModuleReachFacts selected prepared] emptyPreparedReachability
        (outgoing,_) = Projection.discoverPreparedReferences selected advance [] ledger
        expectedMarkers = Set.fromList [marker binder | binder <- [first,second], binder `notElem` imports]
    assert (keys (admittedTops actual) == keys (admittedTops expected)
          && keys (reachedUniques actual) == keys (reachedUniques expected)
          && markers outgoing == expectedMarkers)
      "indexed HOME import selection changed a recursive group's definitions, reachability or references"

-- Generated replacement histories exercise the production reach update owner.
-- The independent oracle always scans the current adjacency from all roots.
data ReachOperation = AdmitNode Int [Int] | ReplaceArena [(Int,[Int])] | AddRoot Int
  deriving Show

data ReferenceOperation
  = AdmitReferenceUnit Int
  | GrowReferenceRoot Int
  | ReplaceReferenceUnits [Int]
  deriving Show

-- Each unit borrows one genuine GHC binding group and its original identity
-- census. The oracle rescans the complete current source graph; it never uses
-- the issued reach delta or the discovery ledger to choose expected references.
verifyReferenceHistories :: ProjectionContext -> [PreparedModule] -> IO ()
verifyReferenceHistories base home = do
  totals <- newIORef (0, Map.empty)
  let units = [prepared { preparedBindings = [binding] }
        | prepared <- home, binding <- pmBindings prepared]
      identities = either (error . show) id (preparedTopIdentities home)
      index = Projection.prepareHomeIndex home
      reachFacts selected = map (preparedModuleReachFacts base) selected
      referenceFacts selected = [(prepared, Projection.preparedModuleReferenceFacts base prepared)
        | prepared <- selected]
      seeds context = nonDetEltsUniqSet (Projection.indexedPreparedSeedUniques context index)
      keySet = Set.fromList . map getKey . nonDetEltsUniqSet
      -- Raw uniques preserve the full home's issued private identity census.
      -- Reassigning names from a filtered home would alias different floated
      -- tops that shared an authored spelling before complete preparation.
      completeReach context selected = walk Set.empty (nonDetEltsUniqSet (preparedSeedUniques context home))
        where
          dependencies = Map.fromList [(getKey (varUnique binder), refs)
            | facts <- reachFacts selected, (binder, refs) <- facts]
          walk seen [] = seen
          walk seen (unique:pending)
            | getKey unique `Set.member` seen = walk seen pending
            | otherwise = walk (Set.insert (getKey unique) seen)
                (Map.findWithDefault [] (getKey unique) dependencies ++ pending)
      completeReferences context selected reached = Set.fromList
        [ varName (Projection.referenceBinder fact)
        | prepared <- selected, (binding, _) <- pmBindings prepared
        , any ((`Set.member` reached) . getKey . varUnique) (Projection.topBinders binding)
        , first:_ <- [Projection.topBinders binding]
        , fact <- Map.findWithDefault [] (getKey (varUnique first))
            (Projection.preparedModuleReferenceFacts base prepared)
        , getKey (varUnique (Projection.referenceBinder fact)) `Set.notMember` defined
        , Map.notMember (Projection.referenceSymbol fact) (projectionRetainedGenerations context) ]
        where defined = Set.fromList [getKey (varUnique binder)
                | prepared <- selected, (binding, _) <- pmBindings prepared
                , binder <- Projection.topBinders binding]
      entryIndex = case [n | (n, identity) <- zip [0..] identities, identity == projectionEntry base] of
        [n] -> n
        _ -> error "reference fixture lacks its exact entry root"
      unrooted = base { projectionEntry = (projectionEntry base) { symbolOccurrence = "absent-reference-root" }
        , projectionAuxiliaryRoots = [] }
      history dropFrontier = walk Map.empty unrooted emptyPreparedReachability
        Projection.emptyPreparedReferenceWorklist Map.empty
        where
          walk _ _ _ _ _ [] = ([], True)
          walk admitted context carried references emitted (operation:remaining) =
            let (selected, nextContext, update, additions, priorEmitted) = case operation of
                  AdmitReferenceUnit n -> case Map.lookup n admitted of
                    Just unit -> (admitted, context, AdmitPreparedFacts (reachFacts [unit]), [unit], emitted)
                    Nothing -> let unit = units !! n in
                      (Map.insert n unit admitted, context, AdmitPreparedFacts (reachFacts [unit]), [unit], emitted)
                  GrowReferenceRoot n -> (admitted,
                    context { projectionAuxiliaryRoots = identities !! n : projectionAuxiliaryRoots context },
                    AdmitPreparedFacts [], [], emitted)
                  ReplaceReferenceUnits ns ->
                    let current = Map.fromList [(n, units !! n) | n <- ns]
                        currentUnits = Map.elems current
                    in (current, context, ReplacePreparedFacts (reachFacts currentUnits), currentUnits, Map.empty)
                advance = updatePreparedReachability (seeds nextContext) update carried
                actual = Projection.preparedReachabilityAfter advance
                (frontier, nextReferences) = Projection.discoverPreparedReferences nextContext advance
                  (referenceFacts additions) references
                nextEmitted = Map.union priorEmitted (Map.fromList
                  [(varName binder, binder) | binder <- if dropFrontier then [] else frontier])
                stillExternal = Map.filter (\binder -> not
                  (varUnique binder `elementOfUniqSet` admittedTops actual)) nextEmitted
                complete = completeReach nextContext (Map.elems selected)
                expected = completeReferences nextContext (Map.elems selected) complete
                defined = Set.fromList [getKey (varUnique binder)
                  | prepared <- Map.elems selected, (binding, _) <- pmBindings prepared
                  , binder <- Projection.topBinders binding]
                beforeReach = completeReach context (Map.elems admitted)
                beforeReferences = completeReferences context (Map.elems admitted) beforeReach
                effects = [NewAdmission | AdmitReferenceUnit{} <- [operation],
                    not (Map.keysSet selected `Set.isSubsetOf` Map.keysSet admitted)]
                  ++ [ReplacementRemoval | ReplaceReferenceUnits{} <- [operation],
                    not (Map.keysSet admitted `Set.isSubsetOf` Map.keysSet selected)]
                  ++ [NewlyReached | not (complete `Set.isSubsetOf` beforeReach)]
                  ++ [NewlyReferenced | not (expected `Set.isSubsetOf` beforeReferences)]
                  ++ [DuplicateAdmission | AdmitReferenceUnit n <- [operation], Map.member n admitted]
                  ++ [DuplicateRoot | GrowReferenceRoot n <- [operation],
                    identities !! n `elem` (projectionEntry context : projectionAuxiliaryRoots context)]
                  ++ [NoStateChange | Map.keysSet selected == Map.keysSet admitted,
                    Set.fromList (map getKey (seeds nextContext)) == Set.fromList (map getKey (seeds context))]
                  ++ [EmptySelection | Map.null selected]
                (later, valid) = walk selected nextContext actual nextReferences nextEmitted remaining
                correct = Map.keysSet stillExternal == expected
                  && keySet (reachedUniques actual) == complete
                  && keySet (admittedTops actual) == defined
            in (effects ++ later, correct && valid)
      generator = QC.listOf $ QC.frequency
        [(4, AdmitReferenceUnit <$> QC.chooseInt (0, length units - 1))
        ,(2, GrowReferenceRoot <$> QC.chooseInt (0, length identities - 1))
        ,(2, ReplaceReferenceUnits <$> QC.listOf (QC.chooseInt (0, length units - 1)))]
      shrinkOperation operation = case operation of
        AdmitReferenceUnit n -> map AdmitReferenceUnit (QC.shrink n)
        GrowReferenceRoot n -> map GrowReferenceRoot (QC.shrink n)
        ReplaceReferenceUnits ns -> map ReplaceReferenceUnits (QC.shrink ns)
      allUnits = [0 .. length units - 1]
      calibration = [ReplaceReferenceUnits allUnits, GrowReferenceRoot entryIndex,
        ReplaceReferenceUnits [], ReplaceReferenceUnits allUnits]
  assert (not (null (preparedTargetReferences base home))) "reference history has no genuine external demand"
  assert (snd (history False calibration) && not (snd (history True calibration)))
    "lost reference frontier escaped the independent whole-graph oracle"
  result <- QC.quickCheckWithResult QC.stdArgs { QC.maxSuccess = 160, QC.maxSize = 32 }
    (QC.checkCoverage $ QC.forAllShrink generator (QC.shrinkList shrinkOperation) $ \operations ->
      QC.cover 20 (any (\case AdmitReferenceUnit{} -> True; _ -> False) operations) "unit admission" $
      QC.cover 20 (any (\case GrowReferenceRoot{} -> True; _ -> False) operations) "root growth" $
      QC.cover 20 (any (\case ReplaceReferenceUnits{} -> True; _ -> False) operations) "replacement" $
      QC.cover 5 (any (\case ReplaceReferenceUnits [] -> True; _ -> False) operations) "empty replacement" $
      let guided = [ReplaceReferenceUnits [], ReplaceReferenceUnits allUnits
            , GrowReferenceRoot entryIndex, GrowReferenceRoot entryIndex, AdmitReferenceUnit 0
            , ReplaceReferenceUnits [], AdmitReferenceUnit 0, ReplaceReferenceUnits allUnits]
          (prefix, suffix) = splitAt (length operations `div` 2) operations
          actualOperations = prefix ++ guided ++ suffix
          observed@(effects, _) = history False actualOperations
      in coverHistoryEffects effects $
        QC.cover 20 (NewlyReferenced `elem` effects) "new external references" $
        QC.counterexample (show actualOperations) (QC.ioProperty (recordHistoryEffects totals observed)))
  reportHistoryEffects "reference history" totals
  unless (QC.isSuccess result) (fail "owner-issued reference frontier diverged from full recomputation")

reachHistoryProperty :: IO ()
reachHistoryProperty = do
  totals <- newIORef (0, Map.empty)
  result <- QC.quickCheckWithResult QC.stdArgs { QC.maxSuccess=160, QC.maxSize=40 }
    (QC.checkCoverage $ QC.forAllShrink history (QC.shrinkList shrinkOperation) $ \operations ->
      QC.cover 20 (any isReplacement operations) "site replacement" $
      QC.cover 20 (any isAdmission operations) "pure admission" $
      QC.cover 20 (any isRoot operations) "root growth" $
      QC.cover 5 (any selfCycle operations) "cycles" $
      let guided = [ReplaceArena [], AdmitNode 0 [1], AdmitNode 0 [2], AdmitNode 1 [1]
            , AddRoot 0, AddRoot 0, ReplaceArena [(0, [])], ReplaceArena [], AdmitNode 0 [1]]
          (prefix, suffix) = splitAt (length operations `div` 2) operations
          actualOperations = prefix ++ guided ++ suffix
          observed@(effects, _) = runHistory False actualOperations
      in coverHistoryEffects effects $
        QC.counterexample (show actualOperations) (QC.ioProperty (recordHistoryEffects totals observed)))
  reportHistoryEffects "reach history" totals
  unless (QC.isSuccess result) (fail "component reachability history differs from recomputation")
  -- Mutation calibration: retaining a removed site's edge keeps an unrelated
  -- top reachable. The production replacement must remove that old demand.
  let removed = [AddRoot 0,ReplaceArena [(0,[1]),(1,[])],ReplaceArena [(0,[]),(1,[])]]
  unless (snd (runHistory False removed) && not (snd (runHistory True removed)))
    (fail "site-edge union mutation was not detected")
  where
    history = QC.listOf $ QC.frequency
      [(4,AdmitNode <$> vertex <*> QC.listOf vertex)
      ,(2,ReplaceArena <$> QC.listOf ((,) <$> vertex <*> QC.listOf vertex))
      ,(2,AddRoot <$> vertex)]
    vertex = QC.chooseInt (0,6)
    isReplacement ReplaceArena{} = True
    isReplacement _ = False
    isAdmission AdmitNode{} = True
    isAdmission _ = False
    isRoot AddRoot{} = True
    isRoot _ = False
    selfCycle (AdmitNode node edges) = node `elem` edges
    selfCycle (ReplaceArena rows) = any (\(node,edges) -> node `elem` edges) rows
    selfCycle _ = False
    shrinkOperation operation = case operation of
      AdmitNode node edges -> [AdmitNode smaller remaining | (smaller,remaining) <- QC.shrink (node,edges)]
      ReplaceArena rows -> map ReplaceArena (QC.shrink rows)
      AddRoot root -> map AddRoot (QC.shrink root)
    identifiers = [mkVanillaGlobal (mkSystemName (mkUnique 'r' index) (mkVarOcc ("history" ++ show index))) intTy
      | index <- [0..6]]
    identifier index = identifiers !! index
    facts rows = [[(identifier node,map (varUnique . identifier) edges) | (node,edges) <- Map.toAscList rows]]
    keySet uniques = Set.fromList [index | index <- [0..6]
      , varUnique (identifier index) `elementOfUniqSet` uniques]
    runHistory mutate = walk Map.empty [] emptyPreparedReachability
      where
        walk _ _ _ [] = ([], True)
        walk rows roots carried (operation:remaining) =
          let (nextRows,nextRoots,update) = case operation of
                AdmitNode node edges -> case Map.lookup node rows of
                  Just original -> (rows,roots,AdmitPreparedFacts (facts (Map.singleton node original)))
                  Nothing -> (Map.insert node edges rows,roots,AdmitPreparedFacts (facts (Map.singleton node edges)))
                ReplaceArena incoming ->
                  let replaced = Map.fromList incoming
                  in (replaced,roots,if mutate then AdmitPreparedFacts (facts replaced) else ReplacePreparedFacts (facts replaced))
                AddRoot root -> (rows,root:roots,AdmitPreparedFacts [])
              seeds = case operation of
                AdmitNode{} -> []
                _ -> map (varUnique . identifier) nextRoots
              actual = Projection.preparedReachabilityAfter
                (updatePreparedReachability seeds update carried)
              expected = fullReach nextRows nextRoots
              beforeReach = fullReach rows roots
              effects = [NewAdmission | AdmitNode{} <- [operation],
                  not (Map.keysSet nextRows `Set.isSubsetOf` Map.keysSet rows)]
                ++ [ReplacementRemoval | ReplaceArena{} <- [operation],
                  not (Map.keysSet rows `Set.isSubsetOf` Map.keysSet nextRows)]
                ++ [NewlyReached | not (expected `Set.isSubsetOf` beforeReach)]
                ++ [DuplicateAdmission | AdmitNode n _ <- [operation], Map.member n rows]
                ++ [DuplicateRoot | AddRoot n <- [operation], n `elem` roots]
                ++ [NoStateChange | rows == nextRows && Set.fromList roots == Set.fromList nextRoots]
                ++ [EmptySelection | Map.null nextRows]
              (later, valid) = walk nextRows nextRoots actual remaining
              correct = keySet (reachedUniques actual) == expected
                && keySet (admittedTops actual) == Map.keysSet nextRows
          in (effects ++ later, correct && valid)
    fullReach rows roots = grow Set.empty roots
      where
        grow seen [] = seen
        grow seen (node:pending)
          | node `Set.member` seen = grow seen pending
          | otherwise = grow (Set.insert node seen) (Map.findWithDefault [] node rows ++ pending)

-- The two values are issued by real interface reads/typechecks. Histories
-- exercise only custody operations, never fabricate declaring authority.
data ContextOperation
  = InstallContext Int Int
  | CopyContext Int Int
  | EvictContext Int
  | SelectContexts Int Int Int Bool Bool
  deriving Show

verifyContextHistories :: Module -> OwnerInterfaceContext -> OwnerInterfaceContext -> IO ()
verifyContextHistories owner first second = do
  let generator = QC.listOf $ QC.oneof
        [ InstallContext <$> slot <*> QC.chooseInt (0,1)
        , CopyContext <$> slot <*> slot
        , EvictContext <$> slot
        , SelectContexts <$> slot <*> slot <*> slot <*> QC.arbitrary <*> QC.arbitrary ]
      slot = QC.chooseInt (0,2)
      contexts = [first,second]
      history mutate operations = do
        initial <- mapM (const newOwnerInterfaceCache) [0..2 :: Int]
        let observe caches expected = do
              actual <- mapM (\cache -> lookupOwnerInterface cache owner) caches
              pure $ and [case (value,model) of
                (Nothing,Nothing) -> True
                (Just retained,Just identity) -> sameOwnerInterfaceContext retained (contexts !! identity)
                _ -> False | (value,model) <- zip actual expected]
            replace index value rows = take index rows ++ [value] ++ drop (index+1) rows
            walk _ _ [] = pure True
            walk caches expected (operation:rest) = do
              (next,model) <- case operation of
                InstallContext target identity -> do
                  cacheOwnerInterface (caches !! target) owner (contexts !! (if mutate then 0 else identity))
                  pure (caches,replace target (Just identity) expected)
                CopyContext target source -> do
                  copied <- freezeOwnerInterfaceCache (caches !! source) >>= thawOwnerInterfaceCache
                  pure (replace target copied caches,replace target (expected !! source) expected)
                EvictContext target -> do
                  evictOwnerInterfaceMatching (caches !! target) (== owner)
                  pure (caches,replace target Nothing expected)
                SelectContexts target left right keepLeft keepRight -> do
                  let select index keep = restrictOwnerInterfaceSnapshot
                        (if keep then Set.singleton owner else Set.empty)
                        <$> freezeOwnerInterfaceCache (caches !! index)
                  earlier <- select left keepLeft
                  later <- select right keepRight
                  selected <- thawOwnerInterfaceCache (mergeOwnerInterfaceSnapshots earlier later)
                  let choose = case if keepLeft then expected !! left else Nothing of
                        Just value -> Just value
                        Nothing -> if keepRight then expected !! right else Nothing
                  pure (replace target selected caches,replace target choose expected)
              correct <- observe next model
              if correct then walk next model rest else pure False
        walk initial (replicate 3 Nothing) operations
  let calibrationSteps = [InstallContext 0 0,CopyContext 1 0,InstallContext 0 1
        ,SelectContexts 2 1 0 True True,EvictContext 1]
  calibration <- history False calibrationSteps
  mutated <- history True calibrationSteps
  assert (calibration && not mutated)
    "declaring-context issuer-alias mutation escaped custody recomputation"
  -- Matching interface bytes alone is a deliberately invalid cache identity.
  assert (not (sameOwnerInterfaceContext first second))
    "context identity mutation escaped the independently loaded-owner control"
  result <- QC.quickCheckWithResult QC.stdArgs { QC.maxSuccess=120, QC.maxSize=40 }
    (QC.checkCoverage $ QC.forAllShrink generator (QC.shrinkList (const [])) $ \operations ->
      QC.cover 20 (any (\case CopyContext{} -> True; _ -> False) operations) "copy" $
      QC.cover 20 (any (\case SelectContexts{} -> True; _ -> False) operations) "selected closure" $
      QC.cover 20 (any (\case EvictContext{} -> True; _ -> False) operations) "eviction" $
      QC.cover 20 (any (\case InstallContext _ 1 -> True; _ -> False) operations) "changed issuer" $
      QC.counterexample (show operations) (QC.ioProperty (history False operations)))
  unless (QC.isSuccess result) (fail "retained declaring-context histories diverged")

packageExpansionAuthority :: IO ()
packageExpansionAuthority = withRootProjectionFixture $ \packages environment prepared context -> do
  let root = SymbolIdentity "ghc-internal" "GHC.Internal.List" "value" "reverse" Nothing
      entry = projectionEntry context
      index = Projection.prepareHomeIndex [prepared]
  (identifier,_) <- resolvePackageGlobal environment root >>= either fail pure
  cache <- newFatIfaceCache
  owners <- newOwnerInterfaceCache
  bodies <- newPreparedBodyCache
  slot <- newPackageExpansionWork emptyPackageExpansions
  let recoverFor selected held live requested check = do
        let demand _ roots _ _ = pure [requested | null roots]
        run <- newPreparedRecoveryWithDemandAndReuse packages held check Nothing Nothing demand
          environment cache owners live (Projection.prepareHomeSelection selected index) []
        preparedRecoveryClosure <$> run (projectionEntry selected)
      recover = recoverFor context slot
      units = Map.unions . map preparedComponentUnitRows . closureComponentSelections
      allow _ = pure ()
  cold <- recover bodies identifier allow
  assert (not (Map.null (units cold)))
    ("no completed package expansion for dependency control: " ++ show (closureFailures cold))
  -- An independent cold worklist with the same body cache must produce the
  -- same raw closure, even when the entry changes and bare uses overlap.
  let alternate = context { projectionEntry = entry {symbolOccurrence = "concreteAnswer"} }
      observe closed = let reach = closureReachability closed
                           keys = Set.fromList . map getKey . nonDetEltsUniqSet
                       in (keys (admittedTops reach),keys (reachedUniques reach),closureFailures closed)
      assemblies = mapM (evaluate >=> makeStableName) . closureComponentSelections
      freshFor selected = do
        empty <- newPackageExpansionWork emptyPackageExpansions
        recoverFor selected empty bodies identifier allow
  original <- assemblies cold
  warm <- recoverFor alternate slot bodies identifier allow
  reused <- assemblies warm
  reference <- freshFor alternate
  assert (original == reused && observe warm == observe reference && observe warm /= observe cold)
    "shared package reach changed or leaked its consumer's HOME closure"
  let retained = alternate {projectionRetainedGenerations = Map.singleton root 7}
  withdrawn <- recoverFor retained slot bodies identifier allow
  independent <- freshFor retained
  assert (observe withdrawn == observe independent && observe withdrawn /= observe warm)
    "newly retained package binder kept its outgoing dependencies"
  restored <- recoverFor alternate slot bodies identifier allow
  assert (observe restored == observe reference)
    "withdrawn generation changed the restored package closure"
  -- Identical package inputs can serve a different HOME entry, while
  -- changing only the projection profile still requires fresh code. The
  -- original projection remains addressable through the same checkpoint.
  graphSlot <- newPackageExpansionWork emptyPackageExpansions
  let projectAt selected = do
        result <- newIORef Nothing
        prefix <- newIORef Nothing
        let demand _ [] _ projectTarget = do
              writeIORef prefix (Just (projectTarget []))
              pure [identifier]
            demand _ _ _ projectTarget = do
              projection <- projectTarget [] >>= either (fail . show) pure
              paired <- attachPreparedPackageDemand projection emptyOriginalExternalDemand Map.empty
                >>= either (fail . show) pure
              writeIORef result (Just paired)
              -- A delayed projection of the prefix must not replace this
              -- round's graph after the package roots have grown.
              earlier <- readIORef prefix >>= maybe (fail "missing recovery prefix") pure
              _ <- earlier >>= either (fail . show) pure
              pure []
        run <- newPreparedRecoveryWithDemandAndReuse packages graphSlot allow Nothing Nothing demand
          environment cache owners bodies (Projection.prepareHomeSelection selected index) []
        _ <- run (projectionEntry selected)
        paired <- readIORef result >>= maybe (fail "package recovery missed the final projection") pure
        groups <- evaluate (packageTargetGroups paired)
        assert (not (null groups)) "package projection fixture lacks issued code"
        physical <- makeStableName groups
        pure (physical,map (projectedGroupEncodingBytes . projectedPackageEncoding) groups,
          Projection.packageTargetProgramBytes paired)
  (firstGraph,firstCode,firstTarget) <- projectAt context
  (nextGraph,nextCode,nextTarget) <- projectAt alternate
  (differentGraph,differentCode,_) <- projectAt (alternate {projectionProfile = "different-profile"})
  (again,againCode,_) <- projectAt context
  assert (firstGraph == nextGraph && firstCode == nextCode && firstTarget /= nextTarget
      && differentGraph /= nextGraph && differentCode /= nextCode
      && again == firstGraph && againCode == firstCode)
    "held package graph changed with HOME roots or crossed a projection profile"
  -- A later wave must rebuild the reference ledger from the shared units.
  (extra,_) <- resolvePackageGlobal environment
    (SymbolIdentity "ghc-internal" "GHC.Internal.Base" "value" "id" Nothing) >>= either fail pure
  -- Simulate two concurrent workspaces starting from the same empty
  -- checkpoint. The join may retain both only under the selected issuers.
  (mapper,_) <- resolvePackageGlobal environment
    (SymbolIdentity "ghc-internal" "GHC.Internal.Base" "value" "map" Nothing) >>= either fail pure
  let freshWork = newPackageExpansionWork emptyPackageExpansions
      recoverRoots held requested = do
        let demand _ roots _ _ = pure (if null roots then requested else [])
        run <- newPreparedRecoveryWithDemandAndReuse packages held allow Nothing Nothing demand
          environment cache owners bodies (Projection.prepareHomeSelection context index) []
        closed <- preparedRecoveryClosure <$> run entry
        assert (null (closureFailures closed) && not (Map.null (units closed)))
          "alternate package history failed to recover its actual defining units"
        (,) (observe closed) <$> assemblies closed
  left <- freshWork
  right <- freshWork
  first <- recoverRoots left [identifier]
  second <- recoverRoots right [mapper,extra]
  selectedOwners <- freezeOwnerInterfaceCache owners
  selectedBodies <- freezePreparedBodyCache bodies
  prior <- freezePackageExpansions left
  joined <- rebasePackageExpansions packages selectedOwners selectedBodies prior right
  both <- newPackageExpansionWork joined
  sameFirst <- recoverRoots both [identifier]
  sameSecond <- recoverRoots both [extra,mapper]
  assert (first == sameFirst && second == sameSecond)
    "a compatible sibling package selection was rebuilt or changed during publication"

  -- Even if the discarded bucket is later supplied again, it must not
  -- resurrect an alternative the checkpoint never admitted.
  missing <- newPreparedBodyCache >>= freezePreparedBodyCache
  refusedMerge <- rebasePackageExpansions packages selectedOwners missing prior right
  other <- newPackageExpansionWork refusedMerge
  independentSecond <- recoverRoots other [mapper,extra]
  assert (fst independentSecond == fst second && snd independentSecond /= snd second)
    "sibling join retained a projection absent from the selected body snapshot"

  -- The first snapshot remains independently usable after its successor
  -- has more exact root sets than its retention budget.
  mapM_ (recoverRoots both) [[extra],[identifier,extra],[identifier,mapper]]
  advanced <- freezePackageExpansions both >>= newPackageExpansionWork
  retainedSecond <- recoverRoots advanced [extra,mapper]
  dropped <- recoverRoots advanced [identifier]
  old <- newPackageExpansionWork prior >>= \work -> recoverRoots work [identifier]
  assert (fst dropped == fst first && snd dropped /= snd first
      && old == first && retainedSecond == second)
    "bounded expansion retention changed reach, an older checkpoint, or a still-live alternative"
  -- A stale request that only borrowed its basis cannot revive the
  -- evictions of a newer publication.
  inherited <- newPackageExpansionWork prior
  stale <- rebasePackageExpansions packages selectedOwners selectedBodies emptyPackageExpansions inherited
  rebuilt <- newPackageExpansionWork stale >>= \work -> recoverRoots work [identifier]
  assert (fst rebuilt == fst first && snd rebuilt /= snd first)
    "a stale checkpoint resurrected an inherited package selection"

  let extended held = do
        let more _ roots _ _ = pure $ case roots of
              [] -> [identifier]
              [_] -> [extra]
              _ -> []
        run <- newPreparedRecoveryWithDemandAndReuse packages held allow Nothing Nothing more
          environment cache owners bodies (Projection.prepareHomeSelection alternate index) []
        preparedRecoveryClosure <$> run (projectionEntry alternate)
  grown <- extended slot
  restarted <- newPackageExpansionWork emptyPackageExpansions >>= extended
  assert (observe grown == observe restarted && observe grown /= observe restored)
    "continued recovery from a shared expansion differed from a fresh worklist"
  checked <- newIORef False
  refused <- try (recover bodies identifier (\symbol -> when (symbol == root)
    (writeIORef checked True >> fail "dependency withdrawn"))) :: IO (Either IOError RecoveredClosure)
  seen <- readIORef checked
  assert (seen && either (const True) (const False) refused)
    "a held expansion bypassed the current dependency checker"
  bad <- recover bodies (setIdType identifier boolTy) allow
  assert (any (\case
      IncompatibleImplementation name _ -> name == varName identifier
      _ -> False) (closureFailures bad))
    "a held expansion masked a wrong-typed package root"
  replacement <- newPreparedBodyCache
  fresh <- recover replacement identifier allow
  assert (Map.keysSet (units cold) == Map.keysSet (units fresh)
      && not (or (Map.intersectionWith samePreparedUnit (units cold) (units fresh))))
    "a held expansion resurrected units absent from the consuming body cache"
  -- Same keys do not establish a shared declaring body. Correlate a
  -- proposal with both the losing and winning set of physical units.
  proposed <- freshWork
  newPhysical <- recoverFor context proposed replacement identifier allow >>= assemblies
  independentBodies <- freezePreparedBodyCache replacement
  let mergeInto snapshot = do
        accepted <- rebasePackageExpansions packages selectedOwners snapshot emptyPackageExpansions proposed
        branch <- newPackageExpansionWork accepted
        recoverFor context branch replacement identifier allow >>= assemblies
  lost <- mergeInto selectedBodies
  accepted <- mergeInto independentBodies
  assert (newPhysical == accepted && newPhysical /= lost)
    "a stale sibling lent a selection across independently prepared physical units"

-- Changing the consuming roots preserves the same package group. A second
-- preparation with the same version and declaring context is a distinct owner.
packageGroupContextIsolation :: IO ()
packageGroupContextIsolation = withRootProjectionFixture $ \packages environment _ context -> do
  let owner = mkModule (stringToUnit "ghc-internal") (mkModuleName "GHC.Internal.Show")
      root = SymbolIdentity "ghc-internal" "GHC.Internal.Show" "value" "itos" Nothing
      concrete = (projectionEntry context) { symbolOccurrence = "concreteAnswer" }
      transitive = context { projectionAuxiliaryRoots = [concrete] }
      direct = context { projectionEntry = root, projectionAuxiliaryRoots = [root,concrete] }
      entryOnly = direct { projectionAuxiliaryRoots = [concrete] }
  (identifier,_) <- resolvePackageGlobal environment root >>= either fail pure
  let (variables,bodyType) = splitForAllTyCoVars (varType identifier)
  assert (null variables && isEmptyVarSet (tyCoVarsOfType (snd (splitFunTys bodyType))))
    "package context control requires a genuinely monomorphic answer"
  cache <- newFatIfaceCache
  owners <- newOwnerInterfaceCache
  bodies <- newPreparedBodyCache
  let select = lookupFatIfaceComponents environment cache owner [varName identifier] >>= \case
        FatIfaceComponents selected -> pure selected
        _ -> fail "monomorphic package root lacks its genuine defining component"
  acquire <- newPreparedComponentUnitsPreparerWithPackages packages environment owners bodies
  (completed,priorSelection) <- do
    selection <- select
    witness <- mkWeakPtr selection Nothing
    task <- acquire Nothing selection >>= either (fail . show) pure
    assembled <- runPreparedComponentTask task >>= either (fail . show) evaluate
    pure (assembled,witness)
  performGC
  retainedSelection <- deRefWeak priorSelection
  assert (isNothing retainedSelection) "prepared components still pin the Core selection"
  let modules = preparedComponentModules completed
      seeds = nonDetEltsUniqSet (preparedSeedUniques direct modules)
      reached = admitReachFacts seeds (map (preparedModuleReachFacts direct) modules)
        emptyPreparedReachability
      project cache' selected = projectPreparedPackageGroups cache' selected [completed] reached
      products cache' selected = project cache' selected >>= either (fail . show) observe
      observe rows = do
        let exact = [(projectedBinders group,(projectedPackageDefiningVersion product,
                    projectedPackageInterfaceSha256 product,projectedGroupEncodingBytes encoding))
              | product <- rows,let encoding = projectedPackageEncoding product
              ,let group = projectedGroupEncodingInput encoding]
        assert (not (null exact) && length exact == Map.size (Map.fromList exact)
            && any (elem root . fst) exact)
          "standalone package control lost its actual monomorphic root"
        physical <- forM rows $ \group -> evaluate (projectedGroupEncodingInput (projectedPackageEncoding group))
          >>= makeStableName
        pure (Map.fromList exact,physical,rows)
      bodyHashes = Map.map (\(_,_,bytes) -> shaHex bytes)
  assert (not (null seeds)) "monomorphic package control selected zero roots"
  ownerSnapshot <- freezeOwnerInterfaceCache owners
  let checkpoint cache' = packagePreparedBodySnapshot packages ownerSnapshot <$> freezePreparedBodyCache cache'
  before <- checkpoint bodies
  (transitiveProducts,first,rows) <- products bodies transitive
  let groupBodies = [projectedBody (projectedGroupEncodingInput (projectedPackageEncoding row)) | row <- rows]
  assert (any (not . null . projectedConstructorReplies) groupBodies)
    "package reuse fixture did not select constructor reply evidence"
  (directProducts,second,_) <- products bodies direct
  assert (first == second) "changed target roots re-lowered an already issued package group"
  untouched <- thawPreparedBodyCache before
  after <- checkpoint bodies
  let join = mergePreparedBodySnapshots ownerSnapshot ownerSnapshot
  retained <- thawPreparedBodyCache (join before after)
  (entryProducts,third,_) <- products retained entryOnly
  assert (first == third) "package checkpoint discarded projected groups added to existing units"
  (literalProducts,literal,_) <- products untouched direct
  assert (literalProducts == directProducts && first /= literal)
    "private projection escaped into a previously frozen package checkpoint"
  freshCache <- newPreparedBodyCache
  prepareAgain <- newPreparedComponentUnitsPreparerWithPackages packages environment owners freshCache
  freshTask <- select >>= prepareAgain Nothing >>= either (fail . show) pure
  fresh <- runPreparedComponentTask freshTask >>= either (fail . show) pure
  let previousUnits = preparedComponentUnitRows completed
      freshUnits = preparedComponentUnitRows fresh
      freshModules = preparedComponentModules fresh
      freshReach = admitReachFacts (nonDetEltsUniqSet (preparedSeedUniques direct freshModules))
        (map (preparedModuleReachFacts direct) freshModules) emptyPreparedReachability
  assert (Map.keysSet previousUnits == Map.keysSet freshUnits
      && not (and (Map.intersectionWith samePreparedUnit previousUnits freshUnits)))
    "independent preparation did not exercise equal keys with distinct physical units"
  (freshProducts,distinct,_) <- projectPreparedPackageGroups bodies direct [fresh] freshReach
    >>= either (fail . show) observe
  assert (freshProducts == directProducts && first /= distinct)
    "independent preparation borrowed an earlier unit's projection or changed its bytes"
  (_,afterMiss,_) <- products bodies direct
  assert (afterMiss == first) "a different physical unit displaced the retained projection"
  (_,independentGroups,_) <- projectPreparedPackageGroups freshCache direct [fresh] freshReach
    >>= either (fail . show) observe
  independent <- checkpoint freshCache
  combined <- thawPreparedBodyCache (join before independent)
  (recovered,issued,_) <- products combined direct
  assert (recovered == directProducts && issued /= independentGroups)
    "an independent unit supplied a projection to a matching unprojected key"
  (_,repeated,_) <- products combined direct
  assert (repeated == issued) "a later independent unit displaced the selected preparation"
  let changed = direct { projectionProfile = "different-profile" }
  (different,_,_) <- products retained changed
  assert (different /= directProducts) "changed projection profile reused the old package envelope"
  let globals = [globalIdentity global | body <- groupBodies, global <- projectedGlobals body]
  imported <- case globals of
    [] -> fail "package generation control lacks an import"
    symbol:_ -> pure symbol
  let captures = direct { projectionRetainedGenerations = Map.singleton imported 7 }
  expected <- project freshCache captures
  actual <- project bodies captures
  case (expected,actual) of
    (Left failure@InvalidPreparedRepresentation{},Left refusal) | refusal == failure -> pure ()
    _ -> fail "cached package group concealed a retained generation"
  assert (transitiveProducts == directProducts && transitiveProducts == entryProducts)
    ("consuming roots changed standalone package bytes: transitive=" ++ show (bodyHashes transitiveProducts)
      ++ "; direct=" ++ show (bodyHashes directProducts) ++ "; entry=" ++ show (bodyHashes entryProducts))
  assert (bodyHashes transitiveProducts == bodyHashes directProducts
      && bodyHashes transitiveProducts == bodyHashes entryProducts)
    "consuming roots changed standalone package hashes"
  putStrLn ("standalone package products: " ++ show (Map.size transitiveProducts)
    ++ "; hashes=" ++ show (bodyHashes transitiveProducts))

auxiliaryAnswerEvidence :: IO ()
auxiliaryAnswerEvidence = withRootProjectionFixture $ \_ _ prepared context -> do
  let symbol name = (projectionEntry context) { symbolOccurrence = name }
      project roots = either (fail . show) pure (projectPreparedTarget
        (context { projectionAuxiliaryRoots = map symbol roots }) [prepared])
      names = Set.fromList . map (symbolOccurrence . constructorSymbol . constructorIdentity)
        . programConstructors
      concreteNames = Set.fromList ["ConcreteLeft","ConcreteRight"]
  baseline <- project []
  assert (Set.null (Set.intersection concreteNames (names baseline)))
    "concrete answer fixture already constructs its auxiliary-only result"
  polymorphic <- project ["polymorphicAnswer"]
  assert (programTypes polymorphic == programTypes baseline && names polymorphic == names baseline)
    "polymorphic auxiliary answer leaked type or constructor evidence"
  forM_ [["concreteAnswer"],["concretePolymorphicArgument"],
      ["polymorphicAnswer","concreteAnswer"],["concreteAnswer","polymorphicAnswer"]] $ \roots -> do
    concrete <- project roots
    assert (concreteNames `Set.isSubsetOf` names concrete)
      ("concrete auxiliary answer lost its constructors: " ++ show roots)
    assert ("PolymorphicAnswer" `Set.notMember` names concrete)
      ("polymorphic answer was interned beside a concrete root: " ++ show roots)

withRootProjectionFixture :: (PackagePreparationContext -> HscEnv -> PreparedModule -> ProjectionContext -> IO a) -> IO a
withRootProjectionFixture action = bracket newDirectory removePathForcibly $ \directory -> do
  let source = directory </> "ProjectionRootIsolation.hs"
  copyFile "test-prepared-stg/ProjectionRootIsolation.hs" source
  libdir <- getLibdir
  runGhc (Just libdir) $ do
    flags <- getSessionDynFlags
    _ <- setSessionDynFlags (updOptLevel 0 flags)
      { importPaths = [directory], backend = noBackend, ghcLink = NoLink }
    packages <- getSession >>= liftIO . newPackagePreparationContext
    target <- guessTarget source Nothing Nothing
    setTargets [target]
    load LoadAllTargets >>= \case
      Failed -> fail "projection root isolation fixture failed to compile"
      Succeeded -> pure ()
    environment <- getSession
    summary <- getModSummary (mkModuleName "ProjectionRootIsolation")
    parsed <- parseModule summary
    typed <- typecheckModule parsed
    desugared <- desugarModule typed
    (guts,_) <- liftIO (hscTidy environment (coreModule desugared))
    home <- maybe (fail "projection root isolation lacks its completed interface") pure
      (lookupHpt (hsc_HPT environment) (ms_mod_name summary))
    prepared <- liftIO (newFinalizedModule environment home guts
      >>= prepareModule environment (ms_location summary) mempty)
    let entry = case [identity | identity <- either (error . show) id (preparedTopIdentities [prepared])
          , symbolOccurrence identity == "plainEntry"] of
            [identity] -> identity
            _ -> error "projection root isolation lacks its exact entry"
        context = ProjectionContext
          { projectionProfile = "root-projection-isolation", projectionToolchain = "ghc-9.12.2"
          , projectionTarget = TargetDescriptor X86_64 LittleEndian 64 64 "sysv64" []
          , projectionRetainedGenerations = mempty, projectionCurrentOriginals = mempty
          , projectionEntry = entry, projectionAuxiliaryRoots = []
          , projectionFormattingAuthority = Nothing, projectionTimeAuthority = Nothing
          , projectionJsonAuthority = Nothing, projectionTextUnit = Nothing }
    liftIO (action packages environment prepared context)
  where
    newDirectory = do
      (path,handle) <- openTempFile "/tmp" "tidepool-root-projection"
      hClose handle
      removeFile path
      createDirectoryIfMissing True path
      pure path

-- Actual cached HOME bodies, not synthetic authority, establish the release
-- oracle. The selected immutable pair must retain A without pinning B or the
-- mutable cache from which both were frozen.
verifyRecoverySnapshotRelease :: HscEnv -> (Module,[CoreBind]) -> (Module,[CoreBind]) -> IO ()
verifyRecoverySnapshotRelease environment (ownerA,bindingsA) (ownerB,bindingsB) = do
  refused <- try (newPackagePreparationContext environment >> pure ())
  case refused of
    Left PackagePreparationContainsHome -> pure ()
    Left other -> fail ("HOME package preparation refused at the wrong boundary: " ++ show other)
    Right () -> fail "request HOME environment acquired package preparation provenance"
  (selectedOwners,selectedBodies,whole,weakB,weakCache,identityA) <- acquire
  performGC
  fullRetainsB <- isJust <$> deRefWeak weakB
  assert fullRetainsB "full recovery snapshot did not retain its actual cached B body"
  mutableAlive <- isJust <$> deRefWeak weakCache
  assert (not mutableAlive) "immutable snapshot retained its original mutable body cache"
  writeIORef whole Nothing
  performGC
  performGC
  selectedRetainsB <- isJust <$> deRefWeak weakB
  assert (not selectedRetainsB) "selected HOME A snapshot retained unrelated cached B"
  owners <- thawOwnerInterfaceCache selectedOwners
  bodies <- thawPreparedBodyCache selectedBodies
  absent <- lookupOwnerInterface owners ownerB
  assert (not (isJust absent)) "selected HOME snapshot retained B's defining context"
  first <- prepareRecoveredBodies environment owners bodies ownerA bindingsA >>= either (fail . show) pure
  actualA <- makeStableName first
  assert (actualA == identityA) "selected HOME A snapshot lost its exact completed body"
  _ <- prepareRecoveredBodies environment owners bodies ownerB bindingsB >>= either (fail . show) pure
  restoredB <- lookupOwnerInterface owners ownerB
  assert (isJust restoredB) "excluded HOME B could not be independently prepared again"
  where
    acquire = do
      owners <- newOwnerInterfaceCache
      bodies <- newPreparedBodyCache
      first <- prepareRecoveredBodies environment owners bodies ownerA bindingsA >>= either (fail . show) pure
      second <- prepareRecoveredBodies environment owners bodies ownerB bindingsB >>= either (fail . show) pure
      repeated <- prepareRecoveredBodies environment owners bodies ownerB bindingsB >>= either (fail . show) pure
      identityB <- makeStableName second
      repeatedB <- makeStableName repeated
      assert (identityB == repeatedB) "snapshot release fixture did not establish an actual cached B hit"
      identityA <- makeStableName first
      weakB <- mkWeakPtr second Nothing
      weakCache <- mkWeakPtr bodies Nothing
      frozenOwners <- freezeOwnerInterfaceCache owners
      frozenBodies <- freezePreparedBodyCache bodies
      whole <- newIORef (Just (frozenOwners,frozenBodies))
      let selectedOwners = restrictOwnerInterfaceSnapshot (Set.singleton ownerA) frozenOwners
          selectedBodies = restrictPreparedBodySnapshot (Set.singleton ownerA) frozenBodies
      -- Force the same strict snapshot boundary used by persistent nodes before
      -- releasing the broad source snapshots; body payloads remain lazy.
      selectedOwners `seq` selectedBodies `seq`
        pure (selectedOwners,selectedBodies,whole,weakB,weakCache,identityA)

scenario :: IO ()
scenario = do
  root <- getCurrentDirectory
  let source = root </> "test-prepared-stg" </> "RecoveryCaller.hs"
      hiddenSource = root </> "test-prepared-stg" </> "RecoveryHiddenText.hs"
      includes = [root </> "test-prepared-stg"]
  libdir <- trim <$> readProcessGhc ["--print-libdir"]
  runGhc (Just libdir) $ do
    flags <- getSessionDynFlags
    _ <- setSessionDynFlags (updOptLevel 0 flags)
      { importPaths = includes
      , backend = noBackend
      , ghcLink = NoLink
      }
    target <- guessTarget source Nothing Nothing
    hiddenTarget <- guessTarget hiddenSource Nothing Nothing
    setTargets [target, hiddenTarget]
    _ <- load LoadAllTargets
    hsc <- getSession
    selectedText <- liftIO (resolveTextPackageUnit hsc)
    home <- prepareNamed hsc "RecoveryHome"
    caller <- prepareNamed hsc "RecoveryCaller"
    hidden <- prepareNamed hsc "RecoveryHiddenText"
    homeInput <- recoveredInput hsc "RecoveryHome"
    hiddenInput <- recoveredInput hsc "RecoveryHiddenText"
    liftIO (verifyRecoverySnapshotRelease hsc homeInput hiddenInput)
    let modules = [home, caller]
        entry = callerEntry modules
        context = ProjectionContext
          { projectionProfile = Text.pack "w5-b3-prepared-recovery"
          , projectionToolchain = Text.pack "ghc-9.12.2"
          , projectionTarget = TargetDescriptor X86_64 LittleEndian 64 64
              (Text.pack "sysv64") []
          , projectionRetainedGenerations = mempty
          , projectionCurrentOriginals = mempty
          , projectionEntry = entry
          , projectionAuxiliaryRoots = []
          , projectionFormattingAuthority = Nothing
          , projectionTimeAuthority = Nothing
          , projectionJsonAuthority = Nothing
          , projectionTextUnit = selectedText
          }
    bodyCache <- liftIO newPreparedBodyCache
    closure <- liftIO $ do
      verifyRecursiveMemberCut context caller
      verifyReferenceHistories context modules
      cache <- newFatIfaceCache
      ownerCache <- newOwnerInterfaceCache
      recover <- newPreparedRecovery hsc cache ownerCache bodyCache context modules
      first <- recover entry
      let fstUnits = [prepared | prepared <- closureModules first, recoveredFst prepared]
      (fstOwner, fstName) <- case fstUnits of
        [prepared] -> case [varName binder | binder <- topBindersOfModule prepared
              , occNameString (nameOccName (varName binder)) == "fst"] of
          [name] -> pure (pmModule prepared,name)
          _ -> fail "retained context history lacks an exact fst binder"
        _ -> fail "retained context history lacks one fst unit"
      firstContext <- lookupOwnerInterface ownerCache fstOwner >>= maybe
        (fail "recovered fst lacks its retained context") pure
      independentOwners <- newOwnerInterfaceCache
      groups <- lookupFatIfaceExact hsc cache fstName >>= \case
        FatIfaceFound bodies -> pure bodies
        _ -> fail "context history lost the exact original fst body"
      _ <- prepareRecoveredBodies hsc independentOwners bodyCache fstOwner groups >>= either (fail . show) pure
      secondContext <- lookupOwnerInterface independentOwners fstOwner >>= maybe
        (fail "independent fst load lacks its retained context") pure
      assert (not (sameOwnerInterfaceContext firstContext secondContext))
        "independent retained dependency contexts share an issuer"
      verifyContextHistories fstOwner firstContext secondContext
      otherEntry <- case [identity | identity <- either (error . show) id (preparedTopIdentities [home])
                                  , symbolOccurrence identity == Text.pack "homeOther"] of
        [identity] -> pure identity
        found -> fail ("expected homeOther entry, got " ++ show found)
      other <- recover otherEntry
      assertProjectionEquivalent (context { projectionEntry = otherEntry }) other
      assert (not (any recoveredFst (closureModules other)))
        "second target inherited the first target's fst dependency"
      repeated <- recover entry
      assertProjectionEquivalent context repeated
      assert (any recoveredFst (closureModules repeated))
        "returning to the first target lost its defining-module recovery"
      assert (closureFactCacheHits repeated > 0)
        "returning to the first target did not reuse recovered-body facts"
      assert (closureFactCacheHits other == 0)
        "a target without the recovered dependency observed stale recovery facts"
      pure first
    liftIO $ assert (any recoveredFst (closureModules closure))
      "closure did not retain the newly prepared defining module for fst"
    liftIO $ assertProjectionEquivalent context closure
    liftIO $ do
      -- The target embeds its selected fresh HOME bodies, while package
      -- dependencies retain their separately projected module products.
      let homes = closureHomeModules closure
          projectedHomes = [(owner,groups) | (owner,Right groups) <- Projection.preparedModuleProductOutcomes
            (projectPreparedModuleProducts context homes)]
      assert (Set.fromList (map fst projectedHomes) == Set.fromList (map pmModule homes)
          && length [() | (_,groups) <- projectedHomes, group <- groups
                , projectionEntry context `elem` projectedBinders group] == 1)
        "fresh HOME projection lost an owner or its unique entry group"
      let projector = Projection.prepareHomeSelection context (Projection.prepareHomeIndex homes)
          projectTarget name = projectPreparedPackageProjection bodyCache hsc [] name projector
            [] (closureComponentSelections closure) (closureReachability closure) Nothing
          missing = entry {symbolOccurrence = "absentPreparedEntry"}
      projectTarget (symbolOccurrence missing) >>= \case
        Left (MissingPreparedEntry requested) | requested == missing -> pure ()
        _ -> fail "shared package projection reused its initial entry for a different target"
      projection <- projectTarget (symbolOccurrence entry) >>= either (fail . show) pure
      let attach candidate = attachPreparedPackageDemand candidate emptyOriginalExternalDemand Map.empty
            >>= either (fail . show) pure
      paired <- attach projection
      repeated <- attach projection
      assert (Projection.packageTargetId paired /= Projection.packageTargetId repeated
          && Projection.packageTargetProgramBytes paired == Projection.packageTargetProgramBytes repeated
          && Projection.packageTargetProgramDigest paired == Projection.packageTargetProgramDigest repeated)
        "independent target attachments lost distinct issuance or changed program content"
      assert (null (Projection.packageTargetHomeImports paired))
        "fresh embedded HOME bodies require no external HOME coordinate"
      let exports = Set.fromList [identity | product <- packageTargetGroups paired
            , identity <- projectedBinders (projectedGroupEncodingInput (projectedPackageEncoding product))]
          target = packageTargetProgram paired
          targetDefinitions = Set.fromList [identity | group <- programBindings target
            , TopBinding identity _ <- case group of NonRecursive top -> [top]; Recursive tops -> tops]
          imported = Set.fromList (map globalIdentity (programGlobals target))
      assert (not (Set.null exports) && not (Set.null (Set.intersection exports imported)))
        "real package target did not import any of its coissued package exports"
      assert (Set.null (Set.intersection exports targetDefinitions))
        "separated target still embeds its package export bodies"
      assert (projectionEntry context `Set.member` targetDefinitions)
        "separating package code lost the actual target entry"

      -- All tops in the dependency are terminal. Its private names and
      -- module identity must still resolve, and its bodies must stay absent.
      let index = Projection.prepareHomeIndex homes
          homeImports = preparedTopIdentityBindings [home]
          importedContext = context {projectionCurrentOriginals = homeImports}
          imports = Projection.prepareHomeSelection importedContext index
          (_,_,baseReach,_) = Projection.homeRecoveryBasis imports
          importedReach = admitReachFacts
            (nonDetEltsUniqSet (Projection.indexedPreparedSeedUniques importedContext index))
            (map (preparedModuleReachFacts importedContext) (concatMap preparedComponentModules
              (closureComponentSelections closure))) baseReach
      selected <- projectPreparedPackageProjection bodyCache hsc []
        (symbolOccurrence entry) imports [] (closureComponentSelections closure) importedReach Nothing
      projected <- either (fail . show) attach selected
      let importedProgram = packageTargetProgram projected
          globals = map globalIdentity (programGlobals importedProgram)
          selectedHome = [symbol | symbol <- Map.elems homeImports, symbolOccurrence symbol == "homeValue"]
      assert (case selectedHome of
          [symbol] -> symbol `elem` globals && symbol `notElem` Projection.packageTargetImports projected
            && symbol `Set.notMember` Projection.packageTargetLocalHomeBindings projected
          _ -> False) "complete imported HOME owner failed to resolve as an external definition"
    liftIO $ verifyRecoveryPublication hsc context modules closure
    liftIO $ assertReachExpansion context closure
    liftIO $ assertRejectionBoundary context closure
    liftIO $ assert (all (not . namedResidual) (closureFailures closure))
      ("nullary constructor remained a recovery residual: " ++ show (closureFailures closure))
    liftIO $ assert (all (\original -> originalModuleRetained original (closureModules closure)) modules)
      "recovery dropped an original prepared module"
    liftIO $ assertNullaryRecoveryProjection context closure
    liftIO $ incompleteSubsetContract home context
    hiddenClosure <- liftIO $ hidden_defining_module hsc context hidden
    liftIO $ growing_original_packages hsc context home hidden hiddenClosure closure
    queueOwner <- findModule (mkModuleName "Data.FTCQueue") Nothing
    liftIO $ constructor_component_recovery hsc context queueOwner root source
    let typeableOwner = mkModule (stringToUnit "ghc-internal")
          (mkModuleName "GHC.Internal.Data.Typeable.Internal")
    liftIO $ evaluated_constructor_component hsc context typeableOwner
    liftIO $ retainedProjectionBoundary hsc context modules
    liftIO $ putStrLn "prepared recovery closure: ok"
  where
    evaluated_constructor_component hsc context owner = do
      let root = SymbolIdentity (Text.pack (unitString (moduleUnit owner)))
            (Text.pack (moduleNameString (moduleName owner))) "value" "mkTrCon11" Nothing
          selectedContext = context { projectionEntry = root }
      (identifier,_) <- resolvePackageGlobal hsc root >>= either fail pure
      cache <- newFatIfaceCache
      owners <- newOwnerInterfaceCache
      bodies <- newPreparedBodyCache
      selection <- lookupFatIfaceComponents hsc cache owner [varName identifier] >>= \case
        FatIfaceComponents selected -> pure selected
        _ -> fail "Typeable constructor entry has no genuine original component"
      acquire <- newPreparedComponentUnitsPreparer hsc owners bodies
      task <- acquire Nothing selection >>= either (fail . show) pure
      prepared <- preparedComponentModules <$> (runPreparedComponentTask task >>= either (fail . show) pure)
      let canonical = [original | unit <- prepared, (binding,_) <- pmBindings unit, binder <- topBinders binding
            , varName binder == varName identifier, Just original <- [preparedExpectedEntry unit binder]]
          canonicalConstructor = case canonical of
            [original] -> case importedIdLFInfo original of
              LFCon{} -> True
              _ -> False
            _ -> False
      assert canonicalConstructor
        "Typeable regression lacks a canonical evaluated constructor entry"
      program <- either (fail . show) pure (projectPreparedTarget selectedContext prepared)
      let constructors = [identity | group <- programBindings program
            , TopBinding identity (HeapBinding _ Constructor{}) <- case group of
                NonRecursive top -> [top]; Recursive tops -> tops]
      assert (root `elem` constructors)
        "canonical evaluated Typeable entry became a thunk during subset preparation"
      where
        topBinders (Stg.StgTopLifted (Stg.StgNonRec binder _)) = [binder]
        topBinders (Stg.StgTopLifted (Stg.StgRec pairs)) = map fst pairs
        topBinders (Stg.StgTopStringLit binder _) = [binder]

    constructor_component_recovery hsc context owner root source = do
      let symbol occurrence = SymbolIdentity
            (Text.pack (unitString (moduleUnit owner))) (Text.pack (moduleNameString (moduleName owner)))
            "value" occurrence Nothing
          workerRoot = symbol "$WNode"
          viewRoot = symbol "tviewl_go"
          packageContext = context
            { projectionEntry = viewRoot, projectionAuxiliaryRoots = [workerRoot] }
      identifiers <- forM [viewRoot, workerRoot] $ \identity -> do
        (identifier, _) <- resolvePackageGlobal hsc identity >>= either fail pure
        assert (preparedRootIdentity identifier == identity) "queue root differs from canonical package Id"
        pure identifier
      cache <- newFatIfaceCache
      owners <- newOwnerInterfaceCache
      bodies <- newPreparedBodyCache
      acquire <- newPreparedComponentUnitsPreparer hsc owners bodies
      let prepare roots = do
            selection <- lookupFatIfaceComponents hsc cache owner (map varName roots) >>= \case
              FatIfaceComponents selected -> pure selected
              _ -> fail "real FTCQueue component selection failed"
            task <- acquire Nothing selection >>= either (fail . show) pure
            completed <- runPreparedComponentTask task >>= either (fail . show) pure
            pure (selection, completed, preparedComponentModules completed)
          bindings prepared = fmap Map.fromList $ fmap concat $ forM (concatMap pmBindings prepared) $ \(binding, _) -> do
            physical <- evaluate binding >>= makeStableName
            pure [(varName binder, physical) | binder <- topBinders binding]
          workerNames prepared = [varName binder | (binding, _) <- concatMap pmBindings prepared
            , binder <- topBinders binding, isJust (isDataConWorkId_maybe binder)]
      (_, firstComponents, first) <- prepare (take 1 identifiers)
      firstBindings <- bindings first
      (selection, grownComponents, grown) <- prepare identifiers
      assert (length (fatSelectionComponents selection) > 1)
        "queue regression did not select independent components sharing a datatype"
      let names = map varName (concatMap topBindersOfModule grown)
          workers = workerNames grown
      assert (length names == Set.size (Set.fromList names)) "queue assembly duplicated a top"
      assert (not (null workers) && length workers == Set.size (Set.fromList workers))
        "queue assembly lost or duplicated defining constructor workers"
      grownBindings <- bindings grown
      assert (all (\(name, physical) -> Map.lookup name grownBindings == Just physical)
        (Map.toList firstBindings)) "queue growth re-lowered completed component or constructor workers"
      (_, repeatedComponents, repeated) <- prepare (reverse identifiers ++ identifiers)
      repeatedBindings <- bindings repeated
      assert (grownBindings == repeatedBindings) "queue root permutation re-lowered completed units"
      projected <- either (fail . show) pure (projectPreparedTarget packageContext grown)
      repeatedProgram <- either (fail . show) pure (projectPreparedTarget packageContext repeated)
      assert (projected == repeatedProgram) "queue root permutation changed executable identities"
      let packageProducts selectedContext completed prepared = do
            let seeds = nonDetEltsUniqSet (preparedSeedUniques selectedContext prepared)
                reach = admitReachFacts seeds (map (preparedModuleReachFacts selectedContext) prepared)
                  emptyPreparedReachability
            products <- projectPreparedPackageGroups bodies selectedContext [completed] reach
              >>= either (fail . show) pure
            let rows = [(projectedBinders (projectedGroupEncodingInput (projectedPackageEncoding product)),
                         (projectedPackageDefiningVersion product, projectedPackageInterfaceSha256 product,
                          projectedGroupEncodingBytes (projectedPackageEncoding product)))
                       | product <- products]
            assert (not (null rows) && length rows == Map.size (Map.fromList rows))
              "actual package producer emitted no groups or duplicate binder groups"
            assert (all ((== 0) . projectedOriginalOrdinal . projectedGroupEncodingInput
                . projectedPackageEncoding) products)
              "package product identity retained subset-relative ordinals"
            pure (Map.fromList rows)
      firstProducts <- packageProducts
        (packageContext { projectionAuxiliaryRoots = [] }) firstComponents first
      grownProducts <- packageProducts packageContext grownComponents grown
      repeatedProducts <- packageProducts packageContext repeatedComponents repeated
      assert (all (\(binders, bytes) -> Map.lookup binders grownProducts == Just bytes)
        (Map.toList firstProducts)) "package demand growth changed an existing group product"
      assert (grownProducts == repeatedProducts)
        "package demand permutation changed independently reusable group products"

      let defined = Set.fromList [identity | group <- programBindings projected
            , TopBinding identity _ <- case group of NonRecursive top -> [top]; Recursive tops -> tops]
      assert (viewRoot `Set.member` defined && workerRoot `Set.member` defined)
        "projected queue package closure lacks demanded executable definitions"
      -- The same authored producer builds and deconstructs a Node and Leaf;
      -- the central resident smoke supplies native execution of this package.
      output <- readProcessGhc ["-v0", "-i" ++ (root </> "test-prepared-stg"), source, "-e", "queueProbe"]
      assert (trim output == "42") "GHC queue constructor oracle changed"

    projectionResult projection = fmap fst (projection >>= projectSelected)

    assertProjectionEquivalent context closure = do
      let modules = closureModules closure
          old = projectionResult (prepareProjection context modules)
          carried = projectionResult
            (prepareProjectionWithReachability context modules (closureReachability closure))
          component = projectionResult
            (prepareComponentProjectionWithReachability context (closureHomeModules closure)
              (closureComponentSelections closure) (closureReachability closure))
      assert (old == component) "component-backed projection changed complete recomputation"
      assert (old == carried)
        ("carried reachability changed projection for " ++ show (projectionEntry context)
          ++ ": " ++ show (fmap (length . programBindings) old)
          ++ " vs " ++ show (fmap (length . programBindings) carried))

    assertReachExpansion context closure = do
      let modules = closureModules closure
          home = take 2 modules
          recovered = drop 2 modules
          seeds = nonDetEltsUniqSet (preparedSeedUniques context home)
          initial = admitReachFacts seeds (map (preparedModuleReachFacts context) home)
            emptyPreparedReachability
          recoveredFacts = map (preparedModuleReachFacts context) recovered
          partial = admitReachFacts seeds
            (map (map (\(binder, _) -> (binder, []))) recoveredFacts) initial
          expanded = admitReachFacts seeds recoveredFacts partial
      assert (all (`elementOfUniqSet` reachedUniques expanded) seeds)
        "replacement lost seeded tops"
      assert (projectionResult
        (prepareProjectionWithReachability context modules expanded)
          == projectionResult (prepareProjection context modules))
        "incrementally admitted recovered modules changed selection"

    assertRejectionBoundary context closure = do
      let modules = closureModules closure
      case modules of
        home : rest -> case [binder | binder <- topBindersOfModule home
            , varUnique binder `elementOfUniqSet` reachedUniques (closureReachability closure)] of
          selectedBinder : _ -> do
            let rejected = home { preparedSiteRejections =
                  SiteRejection selectedBinder "injected site" : pmSiteRejections home }
                withRejection = rejected : rest
                old = prepareProjection context withRejection
                carried = prepareProjectionWithReachability context withRejection
                  (closureReachability closure)
            assert (fmap (const ()) old == fmap (const ()) carried)
              "carried reachability changed typed site rejection"
            case carried of
              Left (RejectedTypedSite message) | message == "injected site" -> pure ()
              _ -> ioError (userError "reachable injected site was not rejected")
          [] -> ioError (userError "no reached home binder for rejection check")
        [] -> ioError (userError "recovery returned no modules")

    retainedProjectionBoundary hsc context modules = do
      let home = case modules of
            first : _ -> first
            [] -> error "retained projection fixture has no modules"
          identity occurrence = case [symbol | symbol <- either (error . show) id
              (preparedTopIdentities [home]), symbolOccurrence symbol == occurrence] of
            [symbol] -> symbol
            found -> error ("expected " ++ Text.unpack occurrence ++ " identity, got " ++ show found)
          retainedContext = context
            { projectionEntry = identity "homeOther"
            , projectionRetainedGenerations =
                Map.singleton (identity "homeValue") 11
            }
      cache <- newFatIfaceCache
      ownerCache <- newOwnerInterfaceCache
      bodyCache <- newPreparedBodyCache
      retained <- recoverPreparedClosure hsc cache ownerCache bodyCache retainedContext modules
      assertProjectionEquivalent retainedContext retained
      case projectionResult
        (prepareProjectionWithReachability retainedContext (closureModules retained)
          (closureReachability retained)) of
        Right program -> assert
          (any (\global -> globalIdentity global == identity "homeValue"
              && globalRequiredGeneration global == Just 11) (programGlobals program))
          "retained top did not become a generation-bound global"
        Left failure -> ioError (userError ("retained projection failed: " ++ show failure))
      case closureModules retained of
        retainedHome : rest -> case [binder | binder <- topBindersOfModule retainedHome
            , occNameString (nameOccName (varName binder)) == "homeValue"] of
          retainedBinder : _ -> do
            let markedHome = retainedHome
                  { preparedSiteRejections = SiteRejection retainedBinder "skipped site"
                      : pmSiteRejections retainedHome }
                markedModules = markedHome : rest
            assert (projectionResult
              (prepareProjectionWithReachability retainedContext markedModules
                (closureReachability retained))
                == projectionResult (prepareProjection retainedContext markedModules))
              "retained top's skipped site changed projection"
            case prepareProjectionWithReachability retainedContext markedModules
              (closureReachability retained) of
              Right _ -> pure ()
              Left failure -> ioError (userError
                ("retained top's skipped site was rejected: " ++ show failure))
          [] -> ioError (userError "retained fixture has no homeValue binder")
        [] -> ioError (userError "retained recovery returned no modules")

    topBindersOfModule prepared = concatMap (topBinders . fst) (pmBindings prepared)


    recoveredInput hsc name = do
      summary <- getModSummary (mkModuleName name)
      parsed <- parseModule summary
      typed <- typecheckModule parsed
      desugared <- desugarModule typed
      (guts, _) <- liftIO $ hscTidy hsc (coreModule desugared)
      pure (ms_mod summary,cg_binds guts)

    prepareNamed hsc name = do
      summary <- getModSummary (mkModuleName name)
      parsed <- parseModule summary
      typed <- typecheckModule parsed
      desugared <- desugarModule typed
      (guts, _) <- liftIO $ hscTidy hsc (coreModule desugared)
      home <- maybe (fail "loaded module has no finalized home interface") pure
        (lookupHpt (hsc_HPT hsc) (ms_mod_name summary))
      liftIO $ newFinalizedModule hsc home guts >>= prepareModule hsc (ms_location summary) mempty

    trim = reverse . dropWhile (== '\n') . reverse

    readProcessGhc args = do
      (code, out, err) <- readCreateProcessWithExitCode (proc "ghc" args) ""
      case code of
        ExitSuccess -> pure out
        _ -> ioError (userError ("ghc failed: " ++ err))

    callerEntry modules = case
      [ identity
      | identity <- either (error . show) id (preparedTopIdentities modules)
      , symbolOccurrence identity == Text.pack "caller"
      ] of
      [identity] -> identity
      found -> error ("expected one caller entry, got " ++ show found)

    recoveredFst prepared =
      moduleNameString (moduleName (pmModule prepared)) /= "RecoveryHome"
      && moduleNameString (moduleName (pmModule prepared)) /= "RecoveryCaller"
      && any topIsFst (pmBindings prepared)

    hidden_defining_module hsc context hidden = do
      hiddenEntry <- case
        [ identity
        | identity <- either (error . show) id (preparedTopIdentities [hidden])
        , symbolOccurrence identity == Text.pack "hiddenText"
        ] of
        [identity] -> pure identity
        found -> ioError (userError
          ("expected one hiddenText entry, got " ++ show found))
      let hiddenContext = context { projectionEntry = hiddenEntry }
      cache <- newFatIfaceCache
      ownerCache <- newOwnerInterfaceCache
      bodyCache <- newPreparedBodyCache
      closure <- recoverPreparedClosure hsc cache ownerCache bodyCache hiddenContext [hidden]
      let isTextShow owner = moduleNameString (moduleName owner) == "Data.Text.Show"
          preparedTextShow = [ prepared
            | prepared <- closureModules closure, isTextShow (pmModule prepared) ]
          finderResiduals = [ failure
            | failure@(DefiningPreparationFailure (RecoveredModuleFinderFailure owner _))
                <- closureFailures closure
            , isTextShow owner ]
      assert (any (not . null . pmBindings) preparedTextShow)
        ("hidden defining Data.Text.Show body was not prepared: "
          ++ show (closureFailures closure))
      assert (null finderResiduals)
        ("hidden defining module retained a finder residual: "
          ++ show finderResiduals)

      -- A fresh recovery factory cannot use the previous target's fact memo.
      -- Thawing the component cache must preserve the actual STG edges, and
      -- selecting a retained binder must cut only this consumer's outgoing edges.
      frozen <- freezePreparedBodyCache bodyCache
      restored <- thawPreparedBodyCache frozen
      replay <- recoverPreparedClosure hsc cache ownerCache restored hiddenContext [hidden]
      let units = Map.unions . map preparedComponentUnitRows . closureComponentSelections
          candidates =
            [ (before,after,binder)
            | (key,before) <- Map.toAscList (units closure)
            , Just after <- [Map.lookup key (units replay)]
            , (binder,_:_) <- snd (Projection.preparedUnitRecoveryFacts hiddenContext before) ]
      (before,after,binder) <- case candidates of
        sample : _ -> pure sample
        [] -> fail "missing a recovered package unit with actual outgoing edges"
      old <- evaluate (preparedUnitReferences before) >>= makeStableName
      new <- evaluate (preparedUnitReferences after) >>= makeStableName
      assert (old == new) "thawing a completed package unit rebuilt its raw STG references"
      let identity = preparedRootIdentity binder
          retained = hiddenContext { projectionRetainedGenerations = Map.singleton identity 11 }
          original = hiddenContext { projectionCurrentOriginals = Map.singleton (varName binder) identity }
          observe (references,edges) = (Map.map (map Projection.referenceSymbol) references,
            [(varName top,map getKey outgoing) | (top,outgoing) <- edges])
      forM_ [hiddenContext,retained,original,hiddenContext] $ \selected -> do
        let cached = Projection.preparedUnitRecoveryFacts selected after
            recomputed = Projection.preparedModuleRecoveryFacts selected (preparedUnitModule after)
        assert (observe cached == observe recomputed)
          "retained package references differed from recomputing the selected body"
        case lookup binder (snd cached) of
          Nothing -> fail "package recovery lost the selected binder"
          Just edges -> assert (null edges == (Map.member identity (projectionRetainedGenerations selected)
            || Map.member (varName binder) (projectionCurrentOriginals selected)))
            "a consumer's dependency cut escaped into the shared package body"
      pure closure

    growing_original_packages hsc context home hidden hiddenClosure callerClosure = do
      let identity prepared occurrence = case
            [symbol | symbol <- either (error . show) id (preparedTopIdentities [prepared])
            , symbolOccurrence symbol == occurrence] of
              [symbol] -> symbol
              found -> error ("unexpected original-package fixture identity: " ++ show found)
          hiddenContext = context { projectionEntry = identity hidden "hiddenText" }
          textRoots = [binder | binder <- preparedTargetReferences hiddenContext [hidden]
            , occNameString (nameOccName (varName binder)) == "$fShowText"]
      textRoot <- case textRoots of
        [binder] -> pure binder
        found -> fail ("expected one Text Show dictionary, got " ++ show (length found))
      fstRoot <- case [binder | prepared <- closureModules callerClosure
          , binder <- topBindersOfModule prepared
          , occNameString (nameOccName (varName binder)) == "fst"] of
        [binder] -> pure binder
        found -> fail ("expected one recovered fst, got " ++ show (length found))
      let showUnits = [prepared | prepared <- closureModules hiddenClosure
            , moduleNameString (moduleName (pmModule prepared)) == "GHC.Internal.Show"]
      let showBinders = Set.fromList (either (error . show) id (preparedTopIdentities showUnits))
      assert (not (Set.null showBinders)) "recovered Show owner has no component binders"
      let sourceRoot = identity home "homeValue"
          entry = identity home "homeOther"
          subset = home { preparedCoverage = ExactBodySubset
            , preparedBindings = filter (any ((== "homeOther") . occNameString . nameOccName . varName)
                . topBinders . fst) (pmBindings home) }
          fixtureContext = context
            { projectionEntry = entry
            , projectionCurrentOriginals = Map.union
                (Map.filter (== sourceRoot) (preparedTopIdentityBindings [home]))
                (preparedTopIdentityBindings showUnits) }
          project roots closed = either (fail . show) (pure . fst) $
            prepareComponentProjectionWithReachability
              (fixtureContext { projectionAuxiliaryRoots = roots })
              (closureHomeModules closed) (closureComponentSelections closed)
              (closureReachability closed) >>= projectSelected
          -- The recovery pump receives two explicit demands from this observer.
          -- Each becomes visible only when the actual projection imports its trigger.
          required program =
            let imported = Set.fromList [globalIdentity global | global <- programGlobals program
                  , globalRequiredGeneration global == Nothing]
            in [preparedRootIdentity textRoot | sourceRoot `Set.member` imported]
              ++ [preparedRootIdentity fstRoot | not (Set.disjoint showBinders imported)]
          resolve roots = forM roots $ \symbol -> do
            (binder, _) <- resolvePackageGlobal hsc symbol >>= either fail pure
            assert (preparedRootIdentity binder == symbol) "fixture resolved a noncanonical package root"
            pure binder
      cache <- newFatIfaceCache
      ownerCache <- newOwnerInterfaceCache
      bodyCache <- newPreparedBodyCache
      setEnv "TIDEPOOL_TIMING" "1"
      factory <- newPreparedRecoveryWithPackageRoots hsc cache ownerCache bodyCache fixtureContext [subset] []
      (initial, initialCount) <- measurePreparations (factory entry)
      initialProgram <- project [] (preparedRecoveryClosure initial)
      let firstRoots = required initialProgram
      assert (firstRoots == [preparedRootIdentity textRoot]) "initial original group did not demand Text"
      (first, firstCount) <- measurePreparations (resolve firstRoots >>= growPreparedRecovery initial)
      firstProgram <- project firstRoots (preparedRecoveryClosure first)
      let secondDemand = required firstProgram
          allRoots = Set.toAscList (Set.fromList (firstRoots ++ secondDemand))
      assert (preparedRootIdentity fstRoot `elem` secondDemand && allRoots /= firstRoots)
        "recovered Text code did not expose the second original group"
      (final, finalCount) <- measurePreparations (resolve allRoots >>= growPreparedRecovery first)
      finalProgram <- project allRoots (preparedRecoveryClosure final)
      let finalDemand = required finalProgram
      assert (all (`elem` allRoots) finalDemand) "two-round fixture did not close package demand"
      forM_ [(cold, jobs) | cold <- [False, True], jobs <- [1,2]] $ \(cold, jobCount) -> do
        (pumpCache, pumpOwners, pumpBodies) <- if cold
          then (,,) <$> newFatIfaceCache <*> newOwnerInterfaceCache <*> newPreparedBodyCache
          else pure (cache, ownerCache, bodyCache)
        grant <- either fail pure (compilerExecutionGrant jobCount)
        waves <- newIORef []
        (withCompilerExecutor (const (pure ())) grant >=> finishCompletion) $ \executor -> do
          let demand _ packageRoots closed = do
                let currentRoots = Set.toAscList (Set.fromList (map preparedRootIdentity packageRoots))
                modifyIORef' waves (++ [Set.fromList currentRoots])
                current <- project currentRoots closed
                let next = required current
                resolve (Set.toAscList (Set.fromList next `Set.difference` Set.fromList currentRoots))
          pumping <- newPreparedRecoveryWithDemand (Just executor) demand hsc pumpCache pumpOwners pumpBodies
            fixtureContext [subset] []
          (pumped, counters) <- measureRecoveryCounts (pumping entry)
          let count name = Map.findWithDefault 0 ("prepared_recover_" ++ name) counters
          when cold $ do
            assert (count "unit_preparations" > 0
                && count "units_started" == count "unit_preparations"
                && count "units_completed" == count "units_started"
                && count "units_failed" == 0
                && count "component_new_groups" > 0
                && count "unit_fact_admissions" > 0
                && count "package_root_additions" == fromIntegral (length allRoots))
              ("cold completion pump did not execute and settle exact component work: " ++ show counters)
          putStrLn ("package completion pump: cold=" ++ show cold ++ ", jobs=" ++ show jobCount
            ++ ", counters=" ++ show (Map.toAscList counters))
          observed <- readIORef waves
          assert (observed == map Set.fromList [[],firstRoots,allRoots])
            ("completion pump changed projected package demand waves: " ++ show observed)
          pumpedProgram <- project allRoots (preparedRecoveryClosure pumped)
          assert (pumpedProgram == finalProgram
              && closureFailures (preparedRecoveryClosure pumped) == closureFailures (preparedRecoveryClosure final))
            "component completion pump disagreed with independent outer-loop recomputation"
      -- Compare with the old outer loop at identical roots, graph and authority.
      oldResults <- forM [[], firstRoots, allRoots] $ \roots -> do
        binders <- resolve roots
        restart <- newPreparedRecoveryWithPackageRoots hsc cache ownerCache bodyCache
          fixtureContext [subset] binders
        measurePreparations (fmap preparedRecoveryClosure (restart entry))
      let oldClosures = map fst oldResults
      oldPrograms <- sequence (zipWith project [[], firstRoots, allRoots] oldClosures)
      assert (oldPrograms == [initialProgram, firstProgram, finalProgram])
        "growing package recovery changed canonical projected programs"
      let newClosures = map preparedRecoveryClosure [initial, first, final]
          oldCount = sum (map snd oldResults)
          newCount = initialCount + firstCount + finalCount
      assert (newCount < oldCount) "continuation did not remove defining-module preparation calls"
      assert (map closureFailures oldClosures == map closureFailures newClosures)
        "continuation changed typed failure witnesses"
      (repeated, repeatedCount) <- measurePreparations (resolve allRoots >>= growPreparedRecovery final)
      assert (repeatedCount == 0)
        "unchanged roots repeated defining-module preparation"
      repeatedProgram <- project allRoots (preparedRecoveryClosure repeated)
      assert (repeatedProgram == finalProgram) "unchanged roots changed canonical output"
      isolated <- factory entry
      isolatedProgram <- project [] (preparedRecoveryClosure isolated)
      assert (isolatedProgram == initialProgram)
        "fresh target inherited grown package roots or body sets"
      let retainedContext = fixtureContext
            { projectionRetainedGenerations = Map.singleton sourceRoot 11 }
      retainedFactory <- newPreparedRecoveryWithPackageRoots hsc cache ownerCache bodyCache
        retainedContext [subset] []
      retained <- retainedFactory entry >>= (\state -> growPreparedRecovery state [fstRoot])
      let retainedClosure = preparedRecoveryClosure retained
      retainedProgram <- either (fail . show) (pure . fst) $
        prepareProjectionWithReachability
          (retainedContext { projectionAuxiliaryRoots = [preparedRootIdentity fstRoot] })
          (closureModules retainedClosure) (closureReachability retainedClosure) >>= projectSelected
      let retainedDemand = required retainedProgram
      assert (null retainedDemand && any (\global -> globalIdentity global == sourceRoot
          && globalRequiredGeneration global == Just 11) (programGlobals retainedProgram))
        "root growth crossed a retained-generation original boundary"
      -- Grow an existing owner in reverse root order. Its enlarged body set
      -- must replace the old facts and retain both executable definitions.
      let sndSymbol = (preparedRootIdentity fstRoot) { symbolOccurrence = "snd" }
      sndRoots <- resolve [sndSymbol]
      small <- growPreparedRecovery initial sndRoots
      (expanded, expandedCount) <- measurePreparations (growPreparedRecovery small [fstRoot])
      let sameOwnerRoots = Set.toAscList (Set.fromList [sndSymbol, preparedRootIdentity fstRoot])
      expandedProgram <- project sameOwnerRoots (preparedRecoveryClosure expanded)
      sameOwnerBinders <- resolve sameOwnerRoots
      restartSameOwner <- newPreparedRecoveryWithPackageRoots hsc cache ownerCache bodyCache
        fixtureContext [subset] sameOwnerBinders
      restartedSameOwner <- preparedRecoveryClosure <$> restartSameOwner entry
      restartedProgram <- project sameOwnerRoots restartedSameOwner
      assert (expandedCount > 0) "larger exact body set did not reprepare its owner"
      assert (expandedProgram == restartedProgram)
        "same-owner root growth changed canonical output or reused stale body facts"
      -- Use genuine compiler-resolved roots to drive the complete recovery
      -- ledger/frontier. Each prefix is compared with a separate target state
      -- and a projection that recomputes reachability from all retained units.
      -- The request caches are shared here; the controls above separately prove
      -- cold execution and settlement rather than only cache-hit assembly.
      let historyRoots = [textRoot, fstRoot, head sndRoots]
          rootSymbols indices = Set.toAscList (Set.fromList
            [preparedRootIdentity (historyRoots !! index) | index <- indices])
          recompute roots closed = either (fail . show) (pure . fst) $
            prepareProjection (fixtureContext { projectionAuxiliaryRoots = roots })
              (closureModules closed) >>= projectSelected
      forM_ [1,2] $ \jobCount -> do
        grant <- either fail pure (compilerExecutionGrant jobCount)
        (withCompilerExecutor (const (pure ())) grant >=> finishCompletion) $ \executor -> do
          setEnv "TIDEPOOL_RECOVERY_CHECK" "1"
          historyFactory <- newPreparedRecoveryWithDemand (Just executor) (\_ _ _ -> pure [])
            hsc cache ownerCache bodyCache fixtureContext [subset] []
          let checkPrefixes _ _ [] = pure True
              checkPrefixes current seen (index:rest) = do
                let nextSeen = seen ++ [index]
                    roots = rootSymbols nextSeen
                grown <- growPreparedRecovery current [historyRoots !! index]
                binders <- resolve roots
                restart <- newPreparedRecoveryWithPackageRoots hsc cache ownerCache bodyCache
                  fixtureContext [subset] binders
                restarted <- restart entry
                let closed = preparedRecoveryClosure grown
                    reference = preparedRecoveryClosure restarted
                selected <- project roots closed
                restartedProgram <- project roots reference
                recomputed <- recompute roots closed
                later <- checkPrefixes grown nextSeen rest
                pure (selected == restartedProgram && selected == recomputed
                  && closureFailures closed == closureFailures reference && later)
          result <- QC.quickCheckWithResult QC.stdArgs { QC.maxSuccess=24, QC.maxSize=6 }
            (QC.forAllShrink (QC.listOf1 (QC.elements [0,1,2])) (QC.shrinkList (const [])) $
              \indices -> QC.classify (length indices > Set.size (Set.fromList indices)) "repeated root" $
                QC.classify (Set.size (Set.fromList indices) > 1) "owner growth" $
                QC.counterexample ("recovery root history " ++ show indices) $
                QC.ioProperty (historyFactory entry >>= \start -> checkPrefixes start [] indices))
          unless (QC.isSuccess result) (fail "full recovery ledger history differs from recomputation")
      -- Calibrate the oracle against omission of a newly demanded real root.
      staleProgram <- recompute [preparedRootIdentity fstRoot] (preparedRecoveryClosure initial)
      completeFst <- growPreparedRecovery initial [fstRoot]
      completeProgram <- recompute [preparedRootIdentity fstRoot] (preparedRecoveryClosure completeFst)
      assert (staleProgram /= completeProgram)
        "full recovery history oracle missed omission of a demanded component"
      -- A failed exact Name remains attempted; growth cannot substitute a
      -- compatible lookup later and erase its original type-mismatch witness.
      bad <- growPreparedRecovery initial [setIdType fstRoot boolTy]
      (retried, retriedCount) <- measurePreparations (growPreparedRecovery bad [fstRoot])
      assert (any (\failure -> case failure of
          IncompatibleImplementation name _ -> name == varName fstRoot
          _ -> False) (closureFailures (preparedRecoveryClosure bad)))
        "wrong-typed root did not retain an exact lookup failure"
      assert (closureFailures (preparedRecoveryClosure retried)
          == closureFailures (preparedRecoveryClosure bad)
          && retriedCount == 0)
        "root growth rescued a failed exact lookup"
      putStrLn ("original package recovery: two expansions; preparation calls old="
        ++ show oldCount ++ ", continued=" ++ show newCount)

    -- Count the existing diagnostic owner instead of widening recovery's
    -- result contract for instrumentation. The suite executes sequentially.
    measurePreparations action = do
      (result, counters) <- measureRecoveryCounts action
      let key = "prepared_recover_module_preparations"
      assert (Map.member key counters) "recovery emitted no preparation count"
      pure (result, Map.findWithDefault 0 key counters)

    measureRecoveryCounts action = do
      setEnv "TIDEPOOL_TIMING" "1"
      bracket (openTempFile "/tmp" "tidepool-recovery-count")
        (\(path, handle) -> hClose handle >> removeFile path) $ \(_, handle) -> do
          result <- bracket (hDuplicate stderr) hClose $ \saved -> do
            hDuplicateTo handle stderr
            action `finally` (hFlush stderr >> hDuplicateTo saved stderr)
          hFlush handle
          hSeek handle AbsoluteSeek 0
          diagnostics <- hGetContents handle
          _ <- evaluate (length diagnostics)
          let counts = Map.fromListWith (+)
                [(name, read count :: Integer)
                | line <- lines diagnostics
                , let fields = words line
                , nameField <- fields, Just name <- [stripPrefix "name=" nameField]
                , isJust (stripPrefix "prepared_recover_" name)
                , countField <- fields, Just count <- [stripPrefix "count=" countField]]
          pure (result, counts)

    topIsFst (binding, _) = any
      ((== "fst") . occNameString . nameOccName . varName)
      (topBinders binding)

    namedResidual (UnsupportedExternalCapability name) =
      occNameString (nameOccName name) == "()"
    namedResidual _ = False

    assertNullaryRecoveryProjection context closure = case
      projectPreparedTarget context (closureModules closure) of
        Left failure -> ioError (userError
          ("recovered caller projection rejected the nullary constructor: " ++ show failure))
        Right program -> do
          let nullaryTops =
                [ binding
                | group <- programBindings program
                , TopBinding symbol binding <- groupItems group
                , symbolNamespace symbol == Text.pack "value"
                , symbolOccurrence symbol == Text.pack "()"
                ]
              nullaryGlobals =
                [ globalIdentity global
                | global <- programGlobals program
                , symbolOccurrence (globalIdentity global) == Text.pack "()"
                ]
          assert (length nullaryTops == 1)
            ("recovered projection did not intern exactly one () object: " ++ show nullaryTops)
          assert (all fieldFree nullaryTops)
            "recovered projection emitted a non-field-free () object"
          assert (null nullaryGlobals)
            ("recovered projection leaked () as an imported global: " ++ show nullaryGlobals)
      where
        groupItems (NonRecursive item) = [item]
        groupItems (Recursive items) = items
        fieldFree (HeapBinding _ (Constructor _ [])) = True
        fieldFree _ = False

    originalModuleRetained original recovered =
      any ((== pmModule original) . pmModule) recovered

    incompleteSubsetContract home context = do
      homeOtherEntry <- case
        [ identity
        | identity <- either (error . show) id (preparedTopIdentities [home])
        , symbolOccurrence identity == Text.pack "homeOther"
        ] of
        [identity] -> pure identity
        found -> ioError (userError ("expected one homeOther entry, got " ++ show found))
      let subset = home
            { preparedCoverage = ExactBodySubset
            , preparedBindings = filter hasHomeOther (pmBindings home)
            }
          subsetContext = context { projectionEntry = homeOtherEntry }
      case projectPreparedTarget subsetContext [subset] of
        Left failure -> ioError (userError
          ("incomplete subset rejected its genuine external global: " ++ show failure))
        Right program -> assert
          (any ((== Text.pack "homeValue") . symbolOccurrence . globalIdentity)
            (programGlobals program))
          "incomplete subset dropped its unresolved homeValue global"
      let complete = subset { preparedCoverage = CompleteSourceModule }
      case projectPreparedTarget subsetContext [complete] of
        Left (MissingPreparedTop _) -> pure ()
        Left failure -> ioError (userError
          ("complete source reported the wrong missing-top failure: " ++ show failure))
        Right _ -> ioError (userError
          "complete source with a missing top unexpectedly projected")
      where
        hasHomeOther (Stg.StgTopLifted binding, _) =
          any ((== "homeOther") . occNameString . nameOccName . varName)
            (bindingBinders binding)
        hasHomeOther _ = False

    topBinders (Stg.StgTopStringLit binder _) = [binder]
    topBinders (Stg.StgTopLifted binding) = bindingBinders binding

    bindingBinders (Stg.StgNonRec binder _) = [binder]
    bindingBinders (Stg.StgRec pairs) = map fst pairs

verifyRecoveryPublication :: HscEnv -> ProjectionContext -> [PreparedModule] -> RecoveredClosure -> IO ()
verifyRecoveryPublication env context modules original = do
  requirePreparedRecoveryPublication "caller" original
  root <- case [binder | binder <- preparedTargetReferences context modules
    , occNameString (nameOccName (varName binder)) == "fst"] of
      [binder] -> pure binder
      found -> fail ("expected one genuine fst recovery input, got " ++ show (length found))
  owner <- maybe (fail "genuine fst input has no defining owner") pure
    (nameModule_maybe (varName root))
  (_,location) <- readPackageInterface env owner >>= either (fail . show) pure
  originalBytes <- BS.readFile (ml_hi_file location)
  bracket (openTempFile "/tmp" "tidepool-recovery-broken-interface")
    (\(path,handle) -> hClose handle >> removeFile path) $ \(path,handle) -> do
      hPutStr handle "not-a-ghc-interface"
      hFlush handle
      hClose handle
      finder <- initFinderCache
      addModuleToFinder finder (GWIB owner NotBoot)
        location {ml_hi_file=path,ml_dyn_hi_file=path}
      let broken = env {hsc_FC=finder}
      -- A custom mutable finder location is captured, not forbidden or reread
      -- by the decoder. Its source path remains provenance, never the temp copy.
      BS.writeFile path originalBytes
      (originalIface, capturedLocation, capturedBody) <- readCapturedDefiningInterface broken owner
        >>= either (fail . show) pure
      assert (ml_hi_file capturedLocation == path && artifactSha256 capturedBody == shaHex originalBytes)
        "captured package interface did not preserve its actual bytes and defining location"
      capturedOwners <- newOwnerInterfaceCache
      held <- capturePreparedPackageInterfaces broken capturedOwners
        [(owner, Just (artifactDigestBytes capturedBody))] >>= either (fail . show) pure
      cached <- lookupOwnerInterface capturedOwners owner >>= maybe
        (fail "captured package has no cached defining context") pure
      assert (isJust (mi_extra_decls originalIface) && isNothing (mi_extra_decls (ownerInterfaceModIface cached)))
        "expected executable Core only in the original package interface"
      BS.writeFile path "not-a-ghc-interface"
      repeated <- capturePreparedPackageInterfaces broken capturedOwners
        [(owner, Just (artifactDigestBytes capturedBody))] >>= either (fail . show) pure
      assert (Map.lookup owner held == Map.lookup owner repeated)
        "retained package context reread its changed defining path"
      crossed <- capturePreparedPackageInterfaces broken capturedOwners [(owner, Just BS.empty)]
      assert (either (const True) (const False) crossed)
        "retained package context accepted a conflicting expected interface seal"
      changed <- readCapturedDefiningInterface broken owner
      assert (either (const True) (const False) changed)
        "captured package acquisition reused a changed custom source without its owner"
      assert (artifactBytes capturedBody == originalBytes && artifactSha256 capturedBody == shaHex originalBytes)
        "later source mutation changed the retained defining byte witness"
      forM_ [False,True] $ \preparedInterface -> do
        cache <- newFatIfaceCache
        when preparedInterface $ do
          body <- lookupFatIfaceExact env cache (varName root)
          case body of
            FatIfaceFound _ -> pure ()
            _ -> fail "genuine fst defining body could not seed the fault history"
        owners <- newOwnerInterfaceCache
        bodies <- newPreparedBodyCache
        failed <- recoverPreparedClosure broken cache owners bodies context modules
        let failures = closureFailures failed
            relevant failure = case failure of
              InterfaceLoadingFailure selected _ -> not preparedInterface && selected == owner
              DefiningPreparationFailure (RecoveredModuleInterfaceFailure selected _) ->
                preparedInterface && selected == owner
              _ -> False
        assert (any relevant failures)
          ("corrupt defining interface lost its typed recovery failure: " ++ show failures)
        published <- try (requirePreparedRecoveryPublication "caller" failed)
        case published of
          Left (RecoveryPublicationFailure target retained) ->
            assert (target == "caller" && any relevant retained)
              "publication did not retain its genuine defining failure"
          Right () -> fail "publication accepted a corrupt defining interface"
        assert (closureFailures failed == failures) "publication changed raw corpus residuals"
      pure ()
  -- These typed semantic residuals remain diagnostic evidence. They do not
  -- claim that the genuine fst body has any of these unsupported properties.
  let semantic = original {closureFailures =
        [ MissingImplementation (varName root) NoExtraDeclarations
        , UnsupportedExternalCapability (varName root)
        , IncompatibleImplementation (varName root) "type refusal"
        , MissingHomeImplementation (varName root) ]}
  requirePreparedRecoveryPublication "caller" semantic

assertOverlapDemand :: IO ()
assertOverlapDemand = do
  let a = mkVanillaGlobal (mkSystemName (mkUnique 'b' 991001) (mkVarOcc "a")) intTy
      b = mkVanillaGlobal (mkSystemName (mkUnique 'b' 991002) (mkVarOcc "b")) intTy
      c = mkVanillaGlobal (mkSystemName (mkUnique 'b' 991003) (mkVarOcc "c")) intTy
      d = mkVanillaGlobal (mkSystemName (mkUnique 'b' 991004) (mkVarOcc "d")) intTy
      e = mkVanillaGlobal (mkSystemName (mkUnique 'b' 991005) (mkVarOcc "e")) intTy
      previous = [ Rec [(a, Var b), (b, Var a)]
                 , Rec [(c, Var d), (d, Var c)] ]
      incoming = Rec [(a, Var c), (c, Var a), (e, Var e)]
      expected = Set.fromList (map varName [a,b,c,d,e])
      grown = extendRecoveryDemand Set.empty previous >>= \known ->
        extendRecoveryDemand known [incoming]
  assert (grown == Just expected) "bridging demand dropped a recursive sibling"
  assert (extendRecoveryDemand expected (incoming : previous) == Nothing)
    "reordered overlapping groups invalidated a complete selection"

assertRepeatedDemand :: IO ()
assertRepeatedDemand = do
  let a = mkVanillaGlobal (mkSystemName (mkUnique 'b' 992001) (mkVarOcc "a")) intTy
      b = mkVanillaGlobal (mkSystemName (mkUnique 'b' 992002) (mkVarOcc "b")) intTy
      c = mkVanillaGlobal (mkSystemName (mkUnique 'b' 992003) (mkVarOcc "c")) intTy
      existing = [Rec [(a, Var b), (b, Var a)]]
      known = Set.fromList (map varName [a,b])
  assert (extendRecoveryDemand Set.empty existing == Just known)
    "initial demand omitted a recursive sibling"
  assert (extendRecoveryDemand known existing == Nothing)
    "duplicate demand invalidated the selection"
  assert (extendRecoveryDemand known [NonRec a (Var c)] == Nothing)
    "a subset lookup or RHS reference invalidated the selection"
  assert (extendRecoveryDemand known [NonRec c (Var a)] == Just (Set.insert (varName c) known))
    "a new singleton binder failed to grow demand"
