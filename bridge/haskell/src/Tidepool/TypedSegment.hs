{-# LANGUAGE ScopedTypeVariables #-}
{-# LANGUAGE TemplateHaskell #-}

module Tidepool.TypedSegment
  ( TypedSegmentPlan, typedSegmentPlan, typedSegmentPlanRoot
  , GeneratedSegmentOperations, typedSegmentUsesWorldEnvironment, validateSegmentChecker
  , typedSegmentPlanItems, typedSegmentReservationDigest, typedSegmentPlanDigest
  , TypedItemPlan(..), TypedItemPlacement(..), plannedItemGeneration, TypedItemBody(..)
  , TypedSegment, typedSegmentOwner, typedSegmentItems, typedSegmentRoots
  , PendingTypedSegment, pendingSegmentItems, pendingSegmentSupportRoots
  , TypedItem, typedItemPlan, typedItemRoot, typedItemInputs
  , typedItemActionType, typedItemCaptures, typedItemPredecessor, typedItemObservation
  , TypedItemInput, typedInputParameter, typedInputCapture
  , TypedCapture, CaptureOrigin(..), typedCaptureIdentifier, typedCaptureType
  , typedCaptureOrigin, typedCaptureFixity
  , TypedObservation, ObservationLift(..), typedObservationIdentifier
  , typedObservationLift, typedObservationValueType
  , TypedSegmentFailure(..), captureTypedSegment, captureTypedExpression, closeTypedSegment, installTypedSegmentRoots
  ) where

import Data.Maybe (isJust, isNothing)
import Tidepool.TypedSegment.Types
import Tidepool.ExactScope
  ( ShippedSources, CanonicalInterfaceAdmission, resolveShippedHomeModuleWithEvidence
  , ShippedHomeModuleOrigin(..), CanonicalAdmissionKind(..) )
import qualified Data.ByteString as BS
import GHC.Utils.Fingerprint (fingerprintByteString)
import Language.Haskell.TH.Syntax (addDependentFile, lift, loc_filename, location, runIO)
import System.FilePath (takeDirectory, (</>))
import Tidepool.CheckedCell (CheckedSegmentExpression, checkedSegmentPlan, checkedSegmentEnvironment,
  checkedSegmentType, checkedSegmentBody, checkedSegmentFixities, checkedSegmentEvidence)
import Tidepool.FinalizedModule.Internal (emptyForeignStubs)
import Control.Exception (throwIO, catch)
import Tidepool.DiagJson (Diag(..), DiagSeverity(..), SourceRejection(..), spanOf)
import Control.Monad (foldM, forM, forM_, unless, when)
import Control.Monad.IO.Class (liftIO)
import Data.Data (Data, Typeable, cast, gmapQ)
import Data.List (nub)
import GHC (GhcTc, GhcRn, HsExpr(..), HsBind, HsBindLR(..), Pat(..), FixitySig(..), unLoc)
import GHC.Hs (HsLocalBinds, HsLocalBindsLR(..), LHsExpr, LPat, ABExport(..), AbsBinds(..), XXExprGhcTc(..), MatchGroup(..), Match(..), GRHSs(..), GRHS(..))
import GHC.Hs.Utils (collectHsBindBinders, collectHsBindsBinders, collectPatBinders, CollectFlag(..))
import GHC.Tc.Types.Evidence (HsWrapper(..), EvBind(..), TcEvBinds(..))
import GHC.HsToCore.Expr (dsLExpr, dsLocalBinds)
import GHC.HsToCore.Binds (dsTcEvBinds_s, dsEvBinds)
import GHC.HsToCore.Match (matchSinglePatVar)
import GHC.HsToCore.Monad (DsM, initDs, newSysLocalDs)
import GHC.Driver.Config.Diagnostic (initDiagOpts, initPrintConfig)
import GHC.Driver.Errors (printOrThrowDiagnostics)
import GHC.Driver.Errors.Types (hoistDsMessage)
import GHC.HsToCore.Utils (cantFailMatchResult, extractMatchResult)
import GHC.Driver.Config.Core.Lint (initLintConfig)
import GHC.Core.Lint (lintExpr)
import GHC.Data.Bag (bagToList, emptyBag)
import GHC.Driver.Ppr (showSDoc)
import GHC.Driver.Session (xopt)
import GHC.LanguageExtensions.Type qualified as LangExt
import GHC.Core.Make (mkCoreLets, mkCoreTup, mkCoreConApps)
import GHC.Core.FVs (bindFreeVars, exprFreeVars, varTypeTyCoVars)
import GHC.Core.Subst (mkEmptySubst, extendSubst, substExpr)
import GHC.Types.Var.Env (VarEnv, mkInScopeSet, emptyVarEnv, extendVarEnv, lookupVarEnv)
import GHC.Types.Var.Set (unionVarSet, emptyVarSet, extendVarSet, elemVarSet)
import GHC.Core.Utils (exprType)
import GHC.Iface.Env (allocateGlobalBinder)
import GHC.Types.Name.Occurrence (mkVarOcc)
import GHC.Types.SrcLoc (noSrcSpan)
import GHC.Parser.Annotation (getLocA)
import GHC.Types.Unique.Set (elementOfUniqSet, nonDetEltsUniqSet)
import GHC.Types.Basic (Boxity(..))
import GHC.Builtin.Types (zonkAnyTyCon, unitTy, unitDataCon, manyDataConTy, intDataCon)
import GHC.Builtin.Types.Prim (intPrimTy)
import Data.Map.Strict qualified as Map
import GHC.Core (Expr(..), Bind(..), Alt(..), isStableUnfolding, CoreExpr, CoreBind, bindersOf, mkApps, mkLams, collectArgs)
import GHC.Core.Type
  ( splitTyConApp_maybe, splitFunTy_maybe, getTyVar_maybe, tyConsOfType, tyCoVarsOfType, mkVisFunTyMany, mkTyVarTy )
import GHC.Core.TyCo.Rep (Scaled(..), Type(CoercionTy))
import GHC.Core.TyCo.Compare (eqType)
import GHC.Core.TyCon (TyCon, tyConName, isAlgTyCon, tyConDataCons, tyConClass_maybe)
import GHC.Core.DataCon (dataConFieldLabels)
import GHC.Core.PatSyn (patSynFieldLabels, patSynMatcher, patSynBuilder)
import GHC.Types.FieldLabel (flSelector)
import GHC.Types.Name.Set (mkNameSet, elemNameSet, isEmptyNameSet)
import GHC.Types.DefaultEnv (defaultList, cd_class, cd_types)
import GHC.Data.FastString (fsLit)
import GHC.Driver.Env (HscEnv, hsc_HPT, hsc_dflags, hsc_NC)
import GHC.Driver.Env.Types (hsc_unit_env, hsc_logger)
import GHC.Tc.Types (TcGblEnv, tcg_mod, tcg_type_env, tcg_binds, tcg_rn_decls, tcg_ev_binds)
import GHC.Tc.Utils.TcType (tcSplitSigmaTy)
import GHC.Types.Avail (AvailInfo(..), availNames)
import GHC.Types.Id (Id, idName, idType, isLocalId, mkExportedVanillaId, setIdType, setIdExported, setIdNotExported, isClassOpId_maybe, idHasRules, realIdUnfolding)
import GHC.Core.Class (className, classAllSelIds)
import GHC.Core.InstEnv (instanceDFunId, is_cls_nm, deleteDFunFromInstEnv)
import GHC.Core.ConLike (ConLike(..))
import GHC.Types.Name (nameModule_maybe, nameOccName, nameSrcSpan)
import GHC.Types.Name.Occurrence (occNameString)
import GHC.Types.PkgQual (PkgQual(OtherPkg))
import GHC.Types.TypeEnv (typeEnvIds)
import GHC.Types.Var (TyVar, isId, varType, varUnique)
import GHC.Unit.Env (ue_units)
import GHC.Unit.Finder (FindResult(..), findImportedModule)
import GHC.Unit.Home.ModInfo (lookupHpt, hm_iface, hm_details)
import GHC.Unit.Module (mkModuleName)
import GHC.Unit.Module.ModDetails (md_types)
import GHC.Unit.Module.ModIface (mi_module, mi_exports, mi_src_hash)
import GHC.Unit.Module.ModGuts (ModGuts(..))
import Tidepool.Session (SessionModule(..), SessionModuleKind(..), Generation(..), sessionModuleString)
import GHC.Unit.Info (PackageName(..))
import GHC.Unit.State (lookupPackageName)
import Tidepool.Logging (compilerDiagnostic)
import Tidepool.ResumePackage (resolveResumeInterface)
import GHC.IfaceToCore (typecheckIface)
import GHC.Tc.Utils.Monad (initIfaceCheck)
import Tidepool.Timing (readTimingEnabled, emitCount)
import Tidepool.Json (jsonString)
import GHC.Utils.Outputable (ppr)

data SegmentOperations = SegmentOperations
  { segmentPureId :: Id
  , segmentPureVariables :: [TyVar]
  , segmentPureValueVariable :: TyVar
  , segmentBindId :: Id
  , segmentBindVariables :: [TyVar]
  , segmentBindValueVariable :: TyVar
  , segmentBindResultVariable :: TyVar
  , segmentFailId :: Id
  , segmentFailVariables :: [TyVar]
  , segmentFailRowVariable :: TyVar
  , segmentEffConstructor :: TyCon
  , segmentSettleId :: Id
  , segmentSettleVariables :: [TyVar]
  , segmentSettleValueVariable :: TyVar
  , segmentResumeId :: Id
  }

-- Bind dispatch to the shipped source captured by this worker. Matching the
-- exported spelling alone would let an earlier HOME root supply its own
-- instance selection, including a different IO policy.
checkerSource :: BS.ByteString
checkerSource = BS.pack $(do
  here <- loc_filename <$> location
  let source = takeDirectory here </> ".." </> ".." </> "lib/Tidepool/Internal/CellExpression.hs"
  addDependentFile source
  lift . BS.unpack =<< runIO (BS.readFile source))

validateSegmentChecker :: ShippedSources -> Map.Map (String,String) CanonicalInterfaceAdmission
  -> TypedSegmentPlan -> HscEnv -> IO ()
validateSegmentChecker sources admitted plan env = case typedSegmentChecker plan of
  ShippedChecker{} -> do
    resolved <- resolveShippedHomeModuleWithEvidence sources env admitted checkerModuleName checkerSource
    actual <- case resolved of
      Right (owner, ShippedPhysicalSource) -> pure owner
      Right (owner, ShippedCapturedSource) -> pure owner
      Right (owner, ShippedCanonicalSource CanonicalSourceOrigin _) -> pure owner
      _ -> throwIO UnprovedSegmentOperations
    home <- maybe (throwIO UnprovedSegmentOperations) pure
      (lookupHpt (hsc_HPT env) (mkModuleName checkerModuleName))
    let iface = hm_iface home
    unless (mi_module iface == actual && mi_src_hash iface == fingerprintByteString checkerSource)
      (throwIO UnprovedSegmentOperations)
  _ -> pure ()

resolveSegmentChecker :: SegmentChecker -> HscEnv -> TcGblEnv -> IO Id
resolveSegmentChecker checker environment checked = case checker of
  LocalChecker -> select (tcg_mod checked) (typeEnvIds (tcg_type_env checked))
  WorldBindings -> throwIO UnprovedSegmentOperations
  ShippedChecker{} -> do
    home <- maybe (throwIO UnprovedSegmentOperations) pure
      (lookupHpt (hsc_HPT environment) (mkModuleName checkerModuleName))
    let iface = hm_iface home
        exports = concatMap availNames (mi_exports iface)
    select (mi_module iface) [identifier | identifier <- typeEnvIds (md_types (hm_details home))
      , idName identifier `elem` exports]
  where
    select owner ids = unique UnprovedSegmentOperations UnprovedSegmentOperations
      [identifier | identifier <- ids
        , occurrence identifier == "__tidepoolCellExpression"
        , nameModule_maybe (idName identifier) == Just owner
        , Just cls <- [isClassOpId_maybe identifier]
        , nameModule_maybe (className cls) == Just owner
        , occNameString (nameOccName (className cls)) == "TidepoolCellExpression"]

resolveSegmentOperations :: HscEnv -> IO SegmentOperations
resolveSegmentOperations environment = do
  iface <- resolveResumeInterface environment >>= either (const (throwIO UnprovedSegmentOperations)) pure
  details <- initIfaceCheck (ppr (mi_module iface)) environment (typecheckIface iface)
  let owner = mi_module iface
      exports = concatMap availNames (mi_exports iface)
      select name = unique UnprovedSegmentOperations UnprovedSegmentOperations
        [identifier | identifier <- typeEnvIds (md_types details)
          , idName identifier `elem` exports, nameModule_maybe (idName identifier) == Just owner
          , occurrence identifier == name]
  pureId <- select "segmentPure"
  bindId <- select "segmentBind"
  failId <- select "segmentFail"
  settleId <- select "settle"
  resumeId <- select "resumeLifted"
  package <- maybe (throwIO UnprovedSegmentOperations) pure
    (lookupPackageName (ue_units (hsc_unit_env environment)) (PackageName (fsLit "freer-simple")))
  found <- findImportedModule environment (mkModuleName "Control.Monad.Freer.Internal") (OtherPkg package)
  effOwner <- case found of Found _ actual -> pure actual; _ -> throwIO UnprovedSegmentOperations
  let (pureVariables, purePredicates, pureBody) = tcSplitSigmaTy (idType pureId)
      (bindVariables, bindPredicates, bindBody) = tcSplitSigmaTy (idType bindId)
      (failVariables, failPredicates, failBody) = tcSplitSigmaTy (idType failId)
  case (splitFunTy_maybe pureBody, splitFunTy_maybe bindBody) of
    (Just (_, _, pureArgument, pureResult), Just (_, _, bindArgument, bindTail))
      | Just valueVariable <- getTyVar_maybe pureArgument
      , Just (constructor, [row, result]) <- splitTyConApp_maybe pureResult
      , Just rowVariable <- getTyVar_maybe row
      , eqType result pureArgument
      , nameModule_maybe (tyConName constructor) == Just effOwner
      , occNameString (nameOccName (tyConName constructor)) == "Eff"
      , Just (_, _, continuation, bindResult) <- splitFunTy_maybe bindTail
      , Just (_, _, input, output) <- splitFunTy_maybe continuation
      , Just inputVariable <- getTyVar_maybe input
      , Just (argumentConstructor, [argumentRow, argumentValue]) <- splitTyConApp_maybe bindArgument
      , Just (resultConstructor, [resultRow, resultValue]) <- splitTyConApp_maybe bindResult
      , Just resultVariable <- getTyVar_maybe resultValue
      , Just bindRowVariable <- getTyVar_maybe argumentRow
      , constructor == argumentConstructor, constructor == resultConstructor
      , eqType argumentRow resultRow, eqType argumentValue input, eqType output bindResult
      , null purePredicates, null bindPredicates
      , sameVariables pureVariables [valueVariable, rowVariable]
      , sameVariables bindVariables [inputVariable, resultVariable, bindRowVariable]
      , Just (_, _, _, failResult) <- splitFunTy_maybe failBody
      , Just (failConstructor, [failRow, failValue]) <- splitTyConApp_maybe failResult
      , failConstructor == constructor
      , Just failRowVariable <- getTyVar_maybe failRow
      , Just failValueVariable <- getTyVar_maybe failValue
      , sameVariables failVariables [failRowVariable, failValueVariable]
      , length failPredicates == 1 ->
          do
            let (settleVariables, settlePredicates, settleBody) = tcSplitSigmaTy (idType settleId)
                (_, resumePredicates, _) = tcSplitSigmaTy (idType resumeId)
            case splitFunTy_maybe settleBody of
              Just (_, _, settleInput, settleResult)
                | Just (inputConstructor, [settleRow, settleValue]) <- splitTyConApp_maybe settleInput
                , inputConstructor == constructor
                , Just settleRowVariable <- getTyVar_maybe settleRow
                , Just settleValueVariable <- getTyVar_maybe settleValue
                , Just (settled, [settledRow, settledValue]) <- splitTyConApp_maybe settleResult
                , nameModule_maybe (tyConName settled) == Just owner
                , occNameString (nameOccName (tyConName settled)) == "Settled"
                , eqType settleRow settledRow, eqType settleValue settledValue
                , null settlePredicates, null resumePredicates
                , sameVariables settleVariables [settleRowVariable, settleValueVariable] ->
                    pure (SegmentOperations pureId pureVariables valueVariable
                      bindId bindVariables inputVariable resultVariable
                      failId failVariables failRowVariable constructor
                      settleId settleVariables settleValueVariable resumeId)
              _ -> throwIO UnprovedSegmentOperations
    _ -> throwIO UnprovedSegmentOperations
  where
    sameVariables actual expected = length actual == length expected
      && all (`elem` actual) expected

pureCore :: SegmentOperations -> Type -> CoreExpr -> CoreExpr
pureCore operations row value = mkApps (Var (segmentPureId operations))
  (map (Type . argument) (segmentPureVariables operations) ++ [value])
  where
    argument variable
      | variable == segmentPureValueVariable operations = exprType value
      | otherwise = row

bindCore :: SegmentOperations -> Type -> Type -> Type -> CoreExpr -> CoreExpr -> CoreExpr
bindCore operations row input output action continuation = mkApps (Var (segmentBindId operations))
  (map (Type . argument) (segmentBindVariables operations) ++ [action, continuation])
  where
    argument variable
      | variable == segmentBindValueVariable operations = input
      | variable == segmentBindResultVariable operations = output
      | otherwise = row

settleCore :: SegmentOperations -> Type -> CoreExpr -> IO CoreExpr
settleCore operations row action = case splitTyConApp_maybe (exprType action) of
  Just (constructor, [actualRow, payload])
    | constructor == segmentEffConstructor operations, eqType actualRow row ->
        pure (mkApps (Var (segmentSettleId operations))
          (map (Type . argument payload) (segmentSettleVariables operations) ++ [action]))
  _ -> throwIO UnprovedSegmentOperations
  where
    argument payload variable
      | variable == segmentSettleValueVariable operations = payload
      | otherwise = row

-- The module path proves its top-level wrapper before handing the same
-- zonked chain and evidence to the item lowerer as the expression path.
captureTypedSegment :: TypedSegmentPlan -> HscEnv -> TcGblEnv -> IO PendingTypedSegment
captureTypedSegment plan environment checked = do
  original <- unique MissingCaptureRoot AmbiguousCaptureRoot
    [identifier | identifier <- typeEnvIds (tcg_type_env checked)
      , occurrence identifier == typedSegmentPlanRoot plan
      , nameModule_maybe (idName identifier) == Just (tcg_mod checked)]
  abstraction <- unique UnprovedRootAbstraction UnprovedRootAbstraction
    [bindings | binding <- tcg_binds checked, XHsBindsLR bindings <- [unLoc binding]
      , [exported] <- [abs_exports bindings], abe_poly exported == original
      , WpHole <- [abe_wrap exported]]
  unless (null (abs_tvs abstraction) && null (abs_ev_vars abstraction)) $
    throwIO UnprovedRootAbstraction
  body <- rootBody abstraction
  renamed <- maybe (throwIO MissingRenamedCaptures) pure (tcg_rn_decls checked)
  captureCheckedBody environment checked plan (Just original) (idType original) body
    (abs_ev_binds abstraction) (collect renamed)

captureTypedExpression :: HscEnv -> CheckedSegmentExpression -> IO PendingTypedSegment
captureTypedExpression environment expression =
  captureCheckedBody environment (checkedSegmentEnvironment expression) (checkedSegmentPlan expression)
    Nothing (checkedSegmentType expression) (checkedSegmentBody expression)
    [EvBinds (checkedSegmentEvidence expression)] (checkedSegmentFixities expression)

captureCheckedBody :: HscEnv -> TcGblEnv -> TypedSegmentPlan -> Maybe Id -> Type
  -> LHsExpr GhcTc -> [TcEvBinds] -> [FixitySig GhcRn] -> IO PendingTypedSegment
captureCheckedBody environment checked plan original checkedType body localEvidence renamedFixities = do
  operations <- resolveSegmentOperations environment
  checker <- if any isObservation (typedSegmentPlanItems plan)
    then Just <$> resolveSegmentChecker (typedSegmentChecker plan) environment checked
    else pure Nothing
  let (variables, predicates, bodyType) = tcSplitSigmaTy checkedType
  row <- case splitTyConApp_maybe bodyType of
    Just (constructor, [row, payload])
      | constructor == segmentEffConstructor operations, eqType payload unitTy
      , null variables, null predicates -> pure row
    _ -> throwIO UnprovedFixedUnitRoot
  checkClosedType (-1) row
  retained <- retainChain operations checker Nothing (typedSegmentPlanItems plan) (unLoc body)
  exports <- identityExports checked
  timing <- readTimingEnabled
  let fixities = Map.fromList
        [(unLoc name, fixity) | FixitySig _ names fixity <- renamedFixities
          , name <- names]
      tops = collectHsBindsBinders CollNoDictBinders (tcg_binds checked)
      -- Direct expression constraints were solved after the support module.
      -- Its module evidence cannot be in scope inside the checked expression.
      moduleEvidence = maybe emptyBag (const (tcg_ev_binds checked)) original
      known = tops ++ typeEnvIds (tcg_type_env checked) ++ map eb_lhs (bagToList moduleEvidence)
  -- Desugar solver bindings once in lexical order. Every item sees GHC's
  -- evidence scope but keeps only its own transitive dictionary dependencies.
  (diagnostics, lowered) <- hoistDsMessage $ initDs environment checked $
    dsEvBinds moduleEvidence $ \topEvidence ->
      dsTcEvBinds_s localEvidence $ \evidence -> do
        actions <- traverse (lowerItem operations row environment) retained
        pure (topEvidence ++ evidence, actions)
  -- A module binding will also be desugared by GHC's module frontend.
  -- Only a free expression owns its warnings here.
  let flags = hsc_dflags environment
  when (isNothing original || isNothing lowered) $
    printOrThrowDiagnostics (hsc_logger environment) (initPrintConfig flags) (initDiagOpts flags) diagnostics
  (bindings, actions) <- maybe (throwIO (ItemDesugaringFailed (-1))) pure lowered
  evidenceGraph <- indexBindings bindings
  let previousCaptures = scanl (++) [] (map retainedCaptures retained)
  items <- forM (zip3 retained previousCaptures actions) $ \(item, previous, (action,captures,observation)) -> do
    let itemPlan = retainedPlan item
        ordinal = plannedItemOrdinal itemPlan
        free = exprFreeVars action
        inputs = [identifier | identifier <- previous, identifier `elementOfUniqSet` free]
    settled <- settleCore operations row action
    let rawCore = keepRequiredEvidence evidenceGraph (mkLams inputs settled)
        core = applyIdentityExports exports rawCore
    when timing $ forM_ [identifier | identifier <- nonDetEltsUniqSet (exprFreeVars rawCore)
        , isId identifier, isLocalId identifier] $ \identifier -> do
      let actual = case lookup identifier exports of Just exported -> exported; Nothing -> identifier
      compilerDiagnostic $ "tidepool-typed-module-reference ordinal=" ++ show ordinal
        ++ " name=" ++ jsonString (showSDoc (hsc_dflags environment) (ppr (idName identifier)))
        ++ " unique=" ++ show (varUnique identifier)
        ++ " identity_export=" ++ show (identifier /= actual)
        ++ " exported_unique=" ++ show (varUnique actual)
        ++ " module_top=" ++ show (actual `elem` tops)
        ++ " type_env=" ++ show (identifier `elem` typeEnvIds (tcg_type_env checked))
    mapM_ (checkAuthoredItemType environment item . idType) inputs
    checkAuthoredItemType environment item (exprType core)
    let payloadType = exprType (mkCoreTup (map Var captures))
    case splitTyConApp_maybe (exprType action) of
      Just (constructor, [actionRow, payload])
        | constructor == segmentEffConstructor operations, eqType row actionRow
        , eqType payload payloadType -> pure ()
      _ -> throwIO (UnprovedItemPayload ordinal)
    descriptors <- forM captures $ \identifier -> do
      checkAuthoredItemType environment item (idType identifier)
      origin <- case plannedItemBody itemPlan of
            LetItem{} -> pure AuthoredLet
            ActionItem{} -> pure ActionOccurrence
            ObservationItem{} -> throwIO (UnprovedCaptureBinding ordinal)
      pure (TypedCapture identifier origin (Map.lookup (idName identifier) fixities))
    checkItemCore environment ordinal known core
    when (any ((== plannedItemEntry itemPlan) . occurrence) known) $
      throwIO (ExistingItemRoot ordinal)
    executable <- case typedObservationLift <$> observation of
      Just PureObservation -> do
        unless (null inputs && null captures && plannedItemPlacement itemPlan == ExpressionPlacement)
          (throwIO (UnprovedItemPayload ordinal))
        pure Nothing
      _ -> do
        -- The live Core and its paired ModDetails share one canonical Name.
        rootName <- allocateGlobalBinder (hsc_NC environment) (tcg_mod checked)
          (mkVarOcc (plannedItemEntry itemPlan)) noSrcSpan
        pure (Just (mkExportedVanillaId rootName (exprType core),core))
    pure (TypedItem itemPlan executable [TypedItemInput identifier identifier | identifier <- inputs]
      (exprType action) descriptors (retainedPredecessor item) observation)
  auxiliary <- if any (isJust . typedItemRoot) items
    then auxiliaryRoots operations environment checked
    else pure []
  pure (PendingTypedSegment (TypedSegment (tcg_mod checked) items auxiliary) tops original)
  where
    isObservation item = case plannedItemBody item of ObservationItem{} -> True; _ -> False

-- GHC's complete-signature AbsBinds can contain a fresh monomorphic clone
-- even when the export is an identity. Its actual export pair, not its Name,
-- proves this substitution. General type/evidence wrappers are not inverted.
identityExports :: TcGblEnv -> IO [(Id,Id)]
identityExports checked = do
  let pairs = [(abe_mono exported, abe_poly exported)
        | binding <- tcg_binds checked
        , XHsBindsLR abstraction <- [unLoc binding]
        , null (abs_tvs abstraction), null (abs_ev_vars abstraction)
        , exported <- abs_exports abstraction
        , WpHole <- [abe_wrap exported]
        , eqType (idType (abe_mono exported)) (idType (abe_poly exported))
        , nameModule_maybe (idName (abe_poly exported)) == Just (tcg_mod checked)]
  unless (length (nub (map fst pairs)) == length pairs) $
    throwIO UnprovedRootAbstraction
  pure pairs

applyIdentityExports :: [(Id,Id)] -> CoreExpr -> CoreExpr
applyIdentityExports exports core
  | null used = core
  | otherwise = substExpr substitution core
  where
    free = exprFreeVars core
    used = [(local, global) | (local, global) <- exports
      , local `elementOfUniqSet` free]
    scope = mkInScopeSet (foldl' unionVarSet free
      [exprFreeVars (Var global) | (_,global) <- used])
    substitution = foldl' (\current (local,global) -> extendSubst current local (Var global))
      (mkEmptySubst scope) used

-- Solver evidence and module support both retain demanded binding groups
-- in their original order. Index each scope once for all of its item roots.
type BindingGraph = VarEnv (Id, Int, CoreBind)

indexBindings :: [CoreBind] -> IO BindingGraph
indexBindings bindings = foldM addDefinition emptyVarEnv
  [(identifier,index,binding) | (index,binding) <- zip [0..] bindings
    , identifier <- bindersOf binding]
  where
    addDefinition graph entry@(identifier,_,_) = case lookupVarEnv graph identifier of
      Just _ -> throwIO (OpenItemCore (-1) [occurrence identifier])
      Nothing -> pure (extendVarEnv graph identifier entry)

demandedGroups :: BindingGraph -> Map.Map Int CoreBind -> CoreExpr -> Map.Map Int CoreBind
demandedGroups graph selected body = close selected (nonDetEltsUniqSet (exprFreeVars body))
  where
    close found [] = found
    close found (reference : rest) = case lookupVarEnv graph reference of
      Nothing -> close found rest
      Just (_,index,_) | Map.member index found -> close found rest
      Just (_,index,binding) -> close (Map.insert index binding found)
        (nonDetEltsUniqSet (foldl' unionVarSet (bindFreeVars binding)
          (map varTypeTyCoVars (bindersOf binding))) ++ rest)

keepRequiredEvidence :: BindingGraph -> CoreExpr -> CoreExpr
keepRequiredEvidence graph body = mkCoreLets (Map.elems (demandedGroups graph Map.empty body)) body

-- These generic entries preserve the existing resume/apply runtime ABI. Their
-- telescope is the actual shipped operation telescope, independent of any item.
auxiliaryRoots :: SegmentOperations -> HscEnv -> TcGblEnv -> IO [CoreBind]
auxiliaryRoots operations environment checked = do
  let (variables, predicates, body) = tcSplitSigmaTy (idType (segmentResumeId operations))
  unless (null predicates) (throwIO UnprovedSegmentOperations)
  case splitFunTy_maybe body of
    Just (_, _, queueType, tailType)
      | Just (_, _, valueType, actionType) <- splitFunTy_maybe tailType
      , Just (constructor, [row, _payload]) <- splitTyConApp_maybe actionType
      , constructor == segmentEffConstructor operations -> do
          (_, built) <- initDs environment checked $ do
            queue <- newSysLocalDs (Scaled manyDataConTy queueType)
            value <- newSysLocalDs (Scaled manyDataConTy valueType)
            function <- newSysLocalDs (Scaled manyDataConTy
              (mkVisFunTyMany valueType actionType))
            integer <- newSysLocalDs (Scaled manyDataConTy intPrimTy)
            intFunction <- newSysLocalDs (Scaled manyDataConTy
              (mkVisFunTyMany (exprType (mkCoreConApps intDataCon [Var integer])) actionType))
            resumed <- liftIO (settleCore operations row
              (mkApps (Var (segmentResumeId operations)) (map (Type . mkTyVarTy) variables ++ [Var queue, Var value])))
            applied <- liftIO (settleCore operations row (App (Var function) (Var value)))
            intApplied <- liftIO (settleCore operations row
              (App (Var intFunction) (mkCoreConApps intDataCon [Var integer])))
            -- Unused telescope variables remain valid erased arguments. No
            -- action result variable becomes a captured value quantifier.
            pure [("__resume", mkLams (variables ++ [queue,value]) resumed),
                  ("__applyValue", mkLams (variables ++ [function,value]) applied),
                  ("__applyEntry", mkLams (variables ++ [intFunction,integer]) intApplied)]
          expressions <- maybe (throwIO UnprovedSegmentOperations) pure built
          forM expressions $ \(name, core) -> do
            when (any ((== name) . occurrence) (typeEnvIds (tcg_type_env checked))) $
              throwIO UnprovedSegmentOperations
            checkItemCore environment (-1) [] core
            rootName <- allocateGlobalBinder (hsc_NC environment) (tcg_mod checked)
              (mkVarOcc name) noSrcSpan
            let root = mkExportedVanillaId rootName (exprType core)
            pure (NonRec root core)
    _ -> throwIO UnprovedSegmentOperations

-- The decoded HPT is the authority for each supplied global. Captures remain
-- values; closing an item's prior-value parameters never replays its predecessor.
closeTypedSegment :: HscEnv -> [(Id,Id)] -> PendingTypedSegment -> IO PendingTypedSegment
closeTypedSegment environment globals pending = do
  let segment = pendingSegmentValue pending
  let expected = [(typedCaptureIdentifier capture, generation)
        | item <- typedSegmentItems segment, Just generation <- [plannedItemGeneration (typedItemPlan item)]
        , capture <- typedItemCaptures item]
  unless (length globals == length expected && length (nub (map fst globals)) == length globals) $
    throwIO UnprovedSegmentGlobals
  forM_ expected $ \(original, generation) -> do
    global <- unique UnprovedSegmentGlobals UnprovedSegmentGlobals
      [target | (source, target) <- globals, source == original]
    let moduleName' = mkModuleName (sessionModuleString (SessionModule ValMod (Generation generation)))
    home <- maybe (throwIO UnprovedSegmentGlobals) pure (lookupHpt (hsc_HPT environment) moduleName')
    unless (nameModule_maybe (idName global) == Just (mi_module (hm_iface home))
      && occurrence global == occurrence original && eqType (idType original) (idType global)
      && any (\actual -> actual == global && eqType (idType actual) (idType global))
        (typeEnvIds (md_types (hm_details home)))) (throwIO UnprovedSegmentGlobals)
  items <- forM (typedSegmentItems segment) $ \item -> do
    arguments <- forM (typedItemInputs item) $ \input -> do
      target <- unique UnprovedSegmentGlobals UnprovedSegmentGlobals
        [global | (source, global) <- globals, source == typedInputCapture input]
      pure (typedInputParameter input, Var target)
    executable <- forM (typedItemExecutable item) $ \(root,body) -> do
      core <- applyInputs (plannedItemOrdinal (typedItemPlan item)) body arguments
      checkItemCore environment (plannedItemOrdinal (typedItemPlan item))
        (pendingSegmentTopIdentifiers pending) core
      pure (setIdType root (exprType core),core)
    pure item {typedItemExecutable = executable}
  pure pending { pendingSegmentValue = segment { typedSegmentItems = items } }
  where
    applyInputs _ expression [] = pure expression
    applyInputs ordinal (Let bindings body) arguments = Let bindings <$> applyInputs ordinal body arguments
    applyInputs ordinal (Tick tick body) arguments = Tick tick <$> applyInputs ordinal body arguments
    applyInputs ordinal (Lam binder body) ((parameter, argument) : rest)
      | binder == parameter, eqType (idType binder) (exprType argument) = do
          let scope = mkInScopeSet (exprFreeVars body `unionVarSet` exprFreeVars argument)
              substitution = extendSubst (mkEmptySubst scope) binder argument
          applyInputs ordinal (substExpr substitution body) rest
    applyInputs ordinal _ _ = throwIO (UnprovedItemParameters ordinal)

-- Item and ABI roots are the driver's only lexical exports. Interface metadata
-- can require further local definitions even when no item calls them.
installTypedSegmentRoots :: HscEnv -> PendingTypedSegment -> ModGuts -> IO (TypedSegment,ModGuts)
installTypedSegmentRoots environment pending guts = do
  let segment = pendingSegmentValue pending
  timing <- readTimingEnabled
  unless (typedSegmentOwner segment == mg_module guts) $
    throwIO UnprovedRootAbstraction
  let synthetic constructor = nameModule_maybe (tyConName constructor) == Just (mg_module guts)
        && occNameString (nameOccName (tyConName constructor)) `elem` ["TidepoolCellExpression", "TidepoolCellPure"]
      privateTypes = filter synthetic (mg_tcs guts)
      mentionsPrivate = mentionsType privateTypes
      roots = typedSegmentRoots segment
      recordFields = [field
        | constructor <- mg_tcs guts, isAlgTyCon constructor
        , dataConstructor <- tyConDataCons constructor
        , field <- dataConFieldLabels dataConstructor]
        ++ concatMap patSynFieldLabels (mg_patsyns guts)
      patternSupportNames = concatMap (\patternSynonym ->
        let (matcher, _, _) = patSynMatcher patternSynonym
        in matcher : maybe [] (\(builder, _, _) -> [builder])
          (patSynBuilder patternSynonym)) (mg_patsyns guts)
      metadataNames = mkNameSet (map flSelector recordFields ++ patternSupportNames)
      metadataIds = map instanceDFunId (mg_insts guts)
        ++ [identifier | binding <- mg_binds guts, identifier <- bindersOf binding
            , idName identifier `elemNameSet` metadataNames]
      metadataRoots = foldl' extendVarSet emptyVarSet metadataIds
      -- Retained instances, records and pattern synonyms reference explicit
      -- local Ids in the finalized interface. Keep those metadata dependencies
      -- through tidy without adding lexical exports. Constructors and class
      -- operations are implicit interface binders; selectors and pattern
      -- synonym matchers/builders are not.
      retain identifier
        | identifier `elemVarSet` metadataRoots = setIdExported identifier
        | otherwise = setIdNotExported identifier
      unexport (NonRec identifier rhs) = NonRec (retain identifier) rhs
      unexport (Rec members) = Rec [(retain identifier,rhs) | (identifier,rhs) <- members]
      bindings = map unexport (mg_binds guts) ++ roots
      identifiers = concatMap bindersOf bindings
  forM_ (typedSegmentItems segment) $ \item ->
    when (any (mentionsPrivate . idType) (typedItemRoot item)
      || any (mentionsPrivate . typedCaptureType) (typedItemCaptures item)) $
        throwIO (UnprovedItemPayload (plannedItemOrdinal (typedItemPlan item)))
  graph <- indexBindings bindings
  forM_ metadataIds $ \identifier -> case lookupVarEnv graph identifier of
    Just (actual,_,_) | eqType (idType actual) (idType identifier) -> pure ()
    _ -> throwIO (OpenItemCore (-1) [occurrence identifier])
  let reverseReferences = foldl' addReverse emptyVarEnv
        [(identifier,rhs) | binding <- bindings, (identifier,rhs) <- bindingPairs binding]
      originalDependents = fmap (\root ->
        (root, findDependents reverseReferences emptyVarSet [root])) (pendingSegmentOriginalRoot pending)
      moduleTops = foldl' extendVarSet emptyVarSet (pendingSegmentTopIdentifiers pending)
      checkReferences ordinal core = forM_ (nonDetEltsUniqSet (exprFreeVars core)) $ \reference ->
        case lookupVarEnv graph reference of
          Nothing -> when (reference `elemVarSet` moduleTops) $
            throwIO (OpenItemCore ordinal [occurrence reference])
          Just (identifier,_,_) -> unless (eqType (idType identifier) (idType reference)) $
            throwIO (OpenItemCore ordinal [occurrence reference])
  support <- foldM (\selected binding -> do
    let ordinal = case [plannedItemOrdinal (typedItemPlan item)
          | item <- typedSegmentItems segment, Just root <- [typedItemRoot item], root `elem` bindersOf binding] of
          [itemOrdinal] -> itemOrdinal
          _ -> -1
    checkBindingType ordinal binding
    foldM (\current core -> do
      checkReferences ordinal core
      checkItemCore environment ordinal identifiers core
      forM_ originalDependents $ \(root, dependents) ->
        when (any (`elemVarSet` dependents) (nonDetEltsUniqSet (exprFreeVars core))) $
          throwIO (OpenItemCore ordinal [occurrence root])
      when timing $ forM_ [reference | reference <- nonDetEltsUniqSet (exprFreeVars core)
          , reference `elemVarSet` moduleTops] $ \reference ->
        compilerDiagnostic $ "tidepool-typed-module-closure ordinal=" ++ show ordinal
          ++ " name=" ++ jsonString (showSDoc (hsc_dflags environment) (ppr (idName reference)))
          ++ " unique=" ++ show (varUnique reference) ++ " bound=True type_eq=True"
      pure (demandedGroups graph current core))
      selected (bindingExpressions binding)) Map.empty roots
  -- The graph includes the issued roots too. Keep only the original prefix
  -- here so a reference to another entry never emits or checks it twice.
  let firstRoot = length (mg_binds guts)
      helpers = Map.elems (Map.takeWhileAntitone (< firstRoot) support)
  forM_ helpers $ \binding -> do
    checkBindingType (-1) binding
    forM_ (bindingExpressions binding) $ \rhs -> do
      checkReferences (-1) rhs
      checkItemCore environment (-1) identifiers rhs
  -- The selected groups retain the original SCC order. Tidy synthesizes
  -- class selectors from mg_tcs and looks up every mg_insts dictionary, so
  -- retire a private checker together with its instances or keep it intact.
  let selected = helpers ++ roots
      exported = guts { mg_exports = [Avail (idName identifier) | NonRec identifier _ <- roots] }
      executable
        -- Even a pure discard publishes its observed nominal type heads.
        | not (any (mentionsPrivate . typedObservationValueType)
            [value | item <- typedSegmentItems segment, Just value <- [typedItemObservation item]])
        , canSliceDriver environment guts privateTypes selected =
            exported { mg_binds = selected, mg_tcs = [], mg_insts = []
                     , mg_inst_env = foldl' deleteDFunFromInstEnv (mg_inst_env guts)
                         (map instanceDFunId (mg_insts guts)) }
        | otherwise = exported { mg_binds = bindings }
  emitCount timing "world.cell.driver_groups_removed"
    (fromIntegral (length bindings - length (mg_binds executable)))
  pure (segment, executable)
  where
    addReverse graph (identifier,rhs) = foldl' (\current reference ->
      extendVarEnv current reference (identifier : maybe [] id (lookupVarEnv current reference)))
      graph (nonDetEltsUniqSet (exprFreeVars rhs))
    findDependents _ found [] = found
    findDependents reverseReferences found (identifier : rest)
      | identifier `elemVarSet` found = findDependents reverseReferences found rest
      | otherwise = findDependents reverseReferences (extendVarSet found identifier)
          (maybe [] id (lookupVarEnv reverseReferences identifier) ++ rest)
    checkBindingType ordinal binding = forM_ (bindingPairs binding) $ \(identifier,rhs) ->
      unless (eqType (idType identifier) (exprType rhs)) $
        throwIO (OpenItemCore ordinal [occurrence identifier])
    bindingPairs (NonRec identifier rhs) = [(identifier,rhs)]
    bindingPairs (Rec values) = values
    bindingExpressions (NonRec _ rhs) = [rhs]
    bindingExpressions (Rec values) = map snd values

mentionsType :: [TyCon] -> Type -> Bool
mentionsType constructors ty = any (`elementOfUniqSet` mentioned) constructors
  where mentioned = tyConsOfType ty

-- A driver containing only value bindings and the private checker classes
-- can lower the selected groups alone. Other declarations, rules and foreign
-- exports introduce independent interface roots. Keep their full module.
canSliceDriver :: HscEnv -> ModGuts -> [TyCon] -> [CoreBind] -> Bool
canSliceDriver environment guts privateTypes selected =
  all checker (mg_tcs guts)
  && all ((`elem` map tyConName privateTypes) . is_cls_nm) (mg_insts guts)
  && null (mg_patsyns guts) && null (mg_fam_insts guts) && null (mg_rules guts)
  && null (mg_complete_matches guts) && null (mg_anns guts)
  && isEmptyNameSet (mg_boot_exports guts) && isNothing (mg_modBreaks guts)
  && not (xopt LangExt.StaticPointers (hsc_dflags environment))
  && null (mg_foreign_files guts) && emptyForeignStubs environment (mg_foreign guts)
  && all (\d -> cd_class d `notElem` privateTypes && not (any private (cd_types d)))
      (defaultList (mg_defaults guts))
  && all independent selected
  where
    checker tc = tc `elem` privateTypes && case tyConClass_maybe tc of
      Just cls -> map occurrence (classAllSelIds cls) ==
        ["__tidepoolCellExpression" | occNameString (nameOccName (className cls)) == "TidepoolCellExpression"]
      Nothing -> False
    private = mentionsType privateTypes
    -- Free local Ids suffice for support selection, but class operations can
    -- be global Ids and a newtype dictionary can survive only in a coercion.
    -- Rules and stable unfoldings supply additional Core outside the RHS.
    binder v = not (private (varType v))
      && not (isId v && (idHasRules v || isStableUnfolding (realIdUnfolding v)))
    independent (NonRec v rhs) = binder v && body rhs
    independent (Rec pairs) = all (\(v,rhs) -> binder v && body rhs) pairs
    body (Var v) = nameModule_maybe (idName v) /= Just (mg_module guts)
      || (isLocalId v && not (private (idType v)))
    body (Lit _) = True
    body (App f a) = body f && body a
    body (Lam v e) = binder v && body e
    body (Let b e) = independent b && body e
    body (Case e v ty alts) = body e && binder v && not (private ty)
      && all (\(Alt _ vs rhs) -> all binder vs && body rhs) alts
    body (Cast e co) = body e && not (private (CoercionTy co))
    body (Tick _ e) = body e
    body (Type ty) = not (private ty)
    body (Coercion co) = not (private (CoercionTy co))

checkClosedType :: Int -> Type -> IO ()
checkClosedType ordinal ty = do
  when (zonkAnyTyCon `elementOfUniqSet` tyConsOfType ty) $
    throwIO (UnresolvedItemType ordinal)
  let free = nonDetEltsUniqSet (tyCoVarsOfType ty)
  unless (null free) (throwIO (OpenCaptureType ordinal (map occurrence free)))

-- The closedness check remains the invariant. Authored occurrences add their
-- actual source location and checked type before the worker renders failure.
checkAuthoredItemType :: HscEnv -> RetainedItem -> Type -> IO ()
checkAuthoredItemType environment item ty = checkClosedType ordinal ty `catch` \failure ->
  case failure of
    UnresolvedItemType index | index >= 0 -> throwIO (SourceDiagnostics
      [Diag (spanOf sourceSpan) DiagError
        ("The type of notebook item " ++ show index ++ " is unresolved: "
          ++ showSDoc (hsc_dflags environment) (ppr ty)
          ++ "\nAdd a concrete type annotation or visible type applications for unconstrained result and progress types. "
          ++ "For example, `requestWithProgress @Text @Text ...` selects Text progress and result types.")])
    _ -> throwIO (failure :: TypedSegmentFailure)
  where
    ordinal = plannedItemOrdinal (retainedPlan item)
    sourceSpan = case retainedBody item of
      RetainedAction _ _ argument _ _ -> getLocA argument
      RetainedObservation _ argument -> getLocA argument
      RetainedLet _ -> case retainedCaptures item of
        identifier:_ -> nameSrcSpan (idName identifier)
        [] -> noSrcSpan

checkItemCore :: HscEnv -> Int -> [Id] -> CoreExpr -> IO ()
checkItemCore environment ordinal known core = do
  let remaining = [variable | variable <- nonDetEltsUniqSet (exprFreeVars core)
        , not (isId variable) || (isLocalId variable && variable `notElem` known)]
  unless (null remaining) (throwIO (OpenItemCore ordinal (map occurrence remaining)))
  case lintExpr (initLintConfig (hsc_dflags environment) known) core of
    Nothing -> pure ()
    Just errors -> throwIO (CaptureCoreLintFailed
      (map (showSDoc (hsc_dflags environment)) (bagToList errors)))

data RetainedItem = RetainedItem
  { retainedPlan :: TypedItemPlan
  , retainedCaptures :: [Id]
  , retainedPredecessor :: Maybe Id
  , retainedBody :: RetainedBody
  }

data RetainedBody
  = RetainedAction Id (LPat GhcTc) (LHsExpr GhcTc) (LHsExpr GhcTc) (Match GhcTc (LHsExpr GhcTc))
  | RetainedLet (HsLocalBinds GhcTc)
  | RetainedObservation Id (LHsExpr GhcTc)

-- The only recursive visit follows the enclosing root's successful chain.
-- Nested authored RHS computations never supply segment item witnesses.
retainChain :: SegmentOperations -> Maybe Id -> Maybe Id -> [TypedItemPlan] -> HsExpr GhcTc -> IO [RetainedItem]
retainChain operations _ _ [] expression = do
  unless (neutralTerminal operations expression) (throwIO UnprovedRootContinuation)
  pure []
retainChain operations checker predecessor (item : items) expression = do
  let ordinal = plannedItemOrdinal item
  case plannedItemBody item of
    LetItem markerName names
      | HsLet _ locals continuation <- stripTyped expression -> do
          let identifiers = exportedIds locals
          marker <- unique (UnprovedItemSequence ordinal) (UnprovedItemSequence ordinal)
            [identifier | identifier <- identifiers, occurrence identifier == markerName]
          unless (eqType (idType marker) unitTy) (throwIO (UnprovedItemSequence ordinal))
          captures <- forM names $ \name -> unique (MissingLetBinder ordinal name) (AmbiguousLetBinder ordinal name)
            [identifier | identifier <- identifiers, occurrence identifier == name]
          let authored = filter (/= marker) identifiers
          unless (length authored == length captures && all (`elem` captures) authored) $
            throwIO (IncompleteLetCapture ordinal)
          rest <- retainChain operations checker (Just marker) items (unLoc continuation)
          pure (RetainedItem item captures predecessor (RetainedLet locals) : rest)
    ActionItem stepName probeName markerName names -> do
      (rhs, continuation) <- bindApplication operations expression
      (patterns, body) <- lambdaRhs continuation
      marker <- unique (UnprovedItemSequence ordinal) (UnprovedItemSequence ordinal)
        [identifier | pattern <- patterns, Just identifier <- [lazyTypedVariable pattern]
          , occurrence identifier == markerName]
      unless (length patterns == 1) (throwIO (UnprovedItemSequence ordinal))
      argument <- identityOccurrence ordinal stepName probeName rhs
      (pattern, success, failure, match) <- patternContinuation ordinal marker body
      let captures = collectPatBinders CollNoDictBinders pattern
      unless (map occurrence captures == names) (throwIO (UnprovedItemSequence ordinal))
      rest <- retainChain operations checker (Just marker) items (unLoc success)
      pure (RetainedItem item captures predecessor
        (RetainedAction marker pattern argument failure match) : rest)
    ObservationItem probeName -> do
      (rhs, continuation) <- bindApplication operations expression
      (patterns, body) <- lambdaRhs continuation
      unitMarker <- unique (UnprovedItemSequence ordinal) (UnprovedItemSequence ordinal)
        [identifier | pattern <- patterns, Just identifier <- [lazyTypedVariable pattern]
          , occurrence identifier == probeName ++ "_unit"]
      unless (length patterns == 1 && eqType (idType unitMarker) unitTy) $
        throwIO (UnprovedItemSequence ordinal)
      (function, argument) <- application rhs
      (probePatterns, probeBody) <- lambdaRhs function
      probe <- unique (UnprovedExpressionOccurrence ordinal) (UnprovedExpressionOccurrence ordinal)
        [identifier | pattern <- probePatterns, Just identifier <- [lazyTypedVariable pattern]
          , occurrence identifier == probeName]
      unless (length probePatterns == 1 && maybe False (\method -> checkerProbe method probe probeBody) checker) $
        throwIO (UnprovedExpressionOccurrence ordinal)
      rest <- retainChain operations checker (Just unitMarker) items (unLoc body)
      pure (RetainedItem item [] predecessor (RetainedObservation probe argument) : rest)
    _ -> throwIO (UnprovedItemSequence ordinal)

bindApplication :: SegmentOperations -> HsExpr GhcTc -> IO (LHsExpr GhcTc, LHsExpr GhcTc)
bindApplication operations expression = case stripTyped expression of
  HsApp _ first continuation
    | HsApp _ function argument <- stripTyped (unLoc first)
    , HsVar _ identifier <- stripTyped (unLoc function)
    , unLoc identifier == segmentBindId operations -> pure (argument, continuation)
  _ -> throwIO UnprovedRootContinuation

patternContinuation :: Int -> Id -> LHsExpr GhcTc
  -> IO (LPat GhcTc, LHsExpr GhcTc, LHsExpr GhcTc, Match GhcTc (LHsExpr GhcTc))
patternContinuation ordinal marker body = case stripTyped (unLoc body) of
  HsCase _ scrutinee MG { mg_alts = alternatives }
    | HsVar _ identifier <- stripTyped (unLoc scrutinee), unLoc identifier == marker
    , [successful, failing] <- unLoc alternatives -> do
        (patterns, success) <- matchRhs (unLoc successful)
        (failurePatterns, failure) <- matchRhs (unLoc failing)
        pattern <- unique (UnprovedItemSequence ordinal) (UnprovedItemSequence ordinal) patterns
        unless (isWildcard failurePatterns) $
          throwIO (UnprovedItemSequence ordinal)
        pure (pattern, success, failure, unLoc successful)
  _ -> throwIO (UnprovedItemSequence ordinal)
  where
    isWildcard [wildcard] = case unLoc wildcard of WildPat{} -> True; _ -> False
    isWildcard _ = False

identityOccurrence :: Int -> String -> String -> LHsExpr GhcTc -> IO (LHsExpr GhcTc)
identityOccurrence ordinal stepName probeName expression = do
  (stepFunction, nested) <- application expression
  proveIdentity stepName stepFunction
  (probeFunction, argument) <- application nested
  proveIdentity probeName probeFunction
  pure argument
  where
    proveIdentity name function = do
      (patterns, body) <- lambdaRhs function
      case patterns of
        [pattern] | Just identifier <- lazyTypedVariable pattern
          , occurrence identifier == name
          , HsVar _ returned <- stripTyped (unLoc body), unLoc returned == identifier -> pure ()
        _ -> throwIO (UnprovedOccurrenceProbe ordinal)

checkerProbe :: Id -> Id -> LHsExpr GhcTc -> Bool
checkerProbe method probe body = case stripTyped (unLoc body) of
  HsApp _ function argument
    | HsVar _ identifier <- stripTyped (unLoc function)
    , unLoc identifier == method
    , HsVar _ value <- stripTyped (unLoc argument), unLoc value == probe -> True
  _ -> False

lowerItem :: SegmentOperations -> Type -> HscEnv -> RetainedItem
  -> DsM (CoreExpr, [Id], Maybe TypedObservation)
lowerItem operations row environment item = do
  let ordinal = plannedItemOrdinal (retainedPlan item)
      captures = retainedCaptures item
  case retainedBody item of
    RetainedLet locals -> do
      action <- dsLocalBinds locals (pureCore operations row (mkCoreTup (map Var captures)))
      pure (action, captures, Nothing)
    RetainedAction marker pattern argument failure successfulMatch -> do
      action <- dsLExpr argument
      let payload = mkCoreTup (map Var captures)
          success = pureCore operations row payload
      failed <- dsLExpr failure >>= liftIO . replaceFailurePayload operations row (exprType payload) ordinal
      result <- matchSinglePatVar marker Nothing (m_ctxt successfulMatch) pattern
        (exprType success) (cantFailMatchResult success)
      matched <- extractMatchResult result failed
      pure (bindCore operations row (idType marker) (exprType payload) action (Lam marker matched), captures, Nothing)
    RetainedObservation probe argument -> do
      value <- dsLExpr argument
      let occurrenceType = idType probe
      liftIO (checkAuthoredItemType environment item occurrenceType)
      (liftKind, resultType) <- case splitTyConApp_maybe occurrenceType of
        Just (constructor, [actualRow, payload]) | constructor == segmentEffConstructor operations -> do
          unless (eqType actualRow row) (liftIO (throwIO (WrongObservationEffectRow ordinal)))
          pure (EffectfulObservation, payload)
        _ -> pure (PureObservation, occurrenceType)
      liftIO (checkAuthoredItemType environment item resultType)
      observed <- newSysLocalDs (Scaled manyDataConTy resultType)
      let unit = mkCoreTup []
          discarded = case liftKind of
            PureObservation -> pureCore operations row unit
            EffectfulObservation -> bindCore operations row resultType unitTy
              value (Lam observed (pureCore operations row unit))
      pure (discarded, [], Just (TypedObservation probe liftKind resultType))

replaceFailurePayload :: SegmentOperations -> Type -> Type -> Int -> CoreExpr -> IO CoreExpr
replaceFailurePayload operations row payload ordinal expression = case collectArgs expression of
  (Var identifier, arguments)
    | identifier == segmentFailId operations
    , length arguments == length (segmentFailVariables operations) + 2
    , (types, [dictionary, message]) <- splitAt (length (segmentFailVariables operations)) arguments
    , and (zipWith actualType (segmentFailVariables operations) types) ->
        pure (mkApps (Var identifier) (map (Type . replacement) (segmentFailVariables operations) ++ [dictionary, message]))
  _ -> throwIO (UnprovedItemSequence ordinal)
  where
    actualType variable (Type ty)
      | variable == segmentFailRowVariable operations = eqType ty row
      | otherwise = eqType ty unitTy
    actualType _ _ = False
    replacement variable
      | variable == segmentFailRowVariable operations = row
      | otherwise = payload

rootBody :: AbsBinds -> IO (LHsExpr GhcTc)
rootBody abstraction = do
  exported <- unique UnprovedRootAbstraction UnprovedRootAbstraction (abs_exports abstraction)
  matches <- unique UnprovedRootAbstraction UnprovedRootAbstraction
    [matches | binding <- abs_binds abstraction
      , FunBind { fun_id = identifier, fun_ext = (WpHole, []), fun_matches = matches } <- [unLoc binding]
      , unLoc identifier == abe_mono exported]
  (patterns, body) <- singleRhs matches
  unless (null patterns) (throwIO UnprovedRootContinuation)
  pure body

singleRhs :: MatchGroup GhcTc (LHsExpr GhcTc) -> IO ([LPat GhcTc], LHsExpr GhcTc)
singleRhs MG { mg_alts = alternatives } = do
  match <- unique UnprovedRootContinuation UnprovedRootContinuation (map unLoc (unLoc alternatives))
  matchRhs match

matchRhs :: Match GhcTc (LHsExpr GhcTc) -> IO ([LPat GhcTc], LHsExpr GhcTc)
matchRhs Match { m_pats = patterns, m_grhss = GRHSs _ [grhs] (EmptyLocalBinds _) }
  | GRHS _ [] body <- unLoc grhs = pure (unLoc patterns, body)
matchRhs _ = throwIO UnprovedRootContinuation

lambdaRhs :: LHsExpr GhcTc -> IO ([LPat GhcTc], LHsExpr GhcTc)
lambdaRhs expression = case stripTyped (unLoc expression) of
  HsLam _ _ matches -> singleRhs matches
  _ -> throwIO UnprovedRootContinuation

application :: LHsExpr GhcTc -> IO (LHsExpr GhcTc, LHsExpr GhcTc)
application expression = case stripTyped (unLoc expression) of
  HsApp _ function argument -> pure (function, argument)
  _ -> throwIO UnprovedRootContinuation

neutralTerminal :: SegmentOperations -> HsExpr GhcTc -> Bool
neutralTerminal operations expression = case stripTyped expression of
  HsApp _ function argument
    | HsVar _ identifier <- stripTyped (unLoc function)
    , unLoc identifier == segmentPureId operations
    , isUnit (stripTyped (unLoc argument)) -> True
  _ -> False
  where
    isUnit (ExplicitTuple _ [] Boxed) = True
    isUnit (XExpr (ConLikeTc constructor _ _)) = constructor == RealDataCon unitDataCon
    isUnit _ = False

lazyTypedVariable :: LPat GhcTc -> Maybe Id
lazyTypedVariable pattern = case unLoc pattern of
  ParPat _ inner -> lazyTypedVariable inner
  LazyPat _ inner -> variable inner
  _ -> Nothing
  where
    variable inner = case unLoc inner of
      VarPat _ identifier -> Just (unLoc identifier)
      ParPat _ parenthesized -> variable parenthesized
      _ -> Nothing

stripTyped :: HsExpr GhcTc -> HsExpr GhcTc
stripTyped expression = case expression of
  HsPar _ inner -> stripTyped (unLoc inner)
  XExpr (WrapExpr _ inner) -> stripTyped inner
  XExpr (ExpandedThingTc _ inner) -> stripTyped inner
  other -> other

exportedIds :: HsLocalBinds GhcTc -> [Id]
exportedIds locals = nub (concatMap (collectHsBindBinders CollNoDictBinders)
  (collect locals :: [HsBind GhcTc]))

collect :: (Data value, Typeable selected) => value -> [selected]
collect value = case cast value of
  Just selected -> [selected]
  Nothing -> concat (gmapQ collect value)

occurrence :: Id -> String
occurrence = occNameString . nameOccName . idName

unique :: TypedSegmentFailure -> TypedSegmentFailure -> [value] -> IO value
unique missing ambiguous values = case values of
  [value] -> pure value
  [] -> throwIO missing
  _ -> throwIO ambiguous
