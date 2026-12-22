-- | Parsed-source lowering for compiler-owned typed effect segments.
-- Authored nested do expressions remain opaque to this rewrite.
module Tidepool.TypedSegment.Source
  ( rewriteParsedSegmentRoot, typedSegmentInputOccurrences
  , ParsedSegmentDemand, prepareSegmentDemand, segmentDemandMatchesSource
  , ParsedModuleDemand, prepareModuleDemand, moduleDemandMatchesSource, moduleDemandCapturedImports
  , projectRefinedDemandImports, DemandImportCache, newDemandImportCache
  , moduleDemandHasBashQuotes, moduleInputOccurrences, moduleInputOccurrencesWithBash, lowerModuleBashQuotes, moduleImportRequests, segmentModuleDemand, annotateModuleDemand, ObservationOperand(..), validateObservationContribution
  , SegmentDemandScope, newSegmentDemandScope, updateSegmentDemandScope, associateSegmentDemandName
  ) where

import Control.Exception (evaluate, throwIO)
import Control.Concurrent.MVar (MVar)
import Data.IORef (IORef, newIORef, readIORef, writeIORef)
import System.Mem.StableName (StableName, makeStableName)
import qualified GHC.Data.EnumSet as EnumSet
import GHC.Driver.Session (generalFlags, warningFlags, fatalWarningFlags)
import GHC.Types.Name.Cache (OrigNameCache, nsNames, nsUniqChar)
import GHC.Types.Error (isEmptyMessages)
import GHC.Unit.Module (Module, moduleName, moduleUnit)
import GHC.Unit.Module.Imported (ImportedBy(..), ImportedModsVal(..))
import GHC.Unit.Module.ModIface (ModIface, mi_module)
import GHC.Unit.Home.ModInfo (HomeModInfo(..), lookupHpt)
import GHC.Unit.Finder (FindResult(..), findImportedModule)
import GHC.Unit.State (UnitState)
import GHC.Unit.Home (isHomeUnit)
import GHC.Rename.Env (lookupGREInfo)
import Language.Haskell.Syntax.ImpExp (IsBootInterface(..))
import Tidepool.Timing (emitCount, readTimingEnabled, timeDetailPhase)
import Control.Monad (forM, foldM, unless)
import Control.Monad.State.Strict (StateT, runStateT, get, put, liftIO)
import qualified Data.ByteString as BS
import Data.Data (Data)
import Data.Generics (everything, everythingBut, everywhere, everywhereM, mkQ, mkT, mkM, extQ)
import Data.List (intersect, nub, sort, sortOn)
import qualified Data.Map.Strict as Map
import qualified Data.Set as Set
import GHC (ParsedSource, ParsedModule(..), ModSummary(..), ModLocation(..), ms_mod_name)
import GHC.Data.Strict qualified as Strict
import GHC.Driver.Session (DynFlags, GeneralFlag(Opt_HelpfulErrors,Opt_DeferOutOfScopeVariables), gopt_set, gopt_unset, xopt)
import GHC.Driver.Errors.Types (GhcMessage(GhcTcRnMessage))
import Tidepool.DiagJson (diagsFromMessages)
import GHC.Driver.Env (HscEnv, hsc_NC, hscUpdateFlags, hsc_HPT, hsc_home_unit, hsc_unit_env, hsc_units)
import GHC.Iface.Env (allocateGlobalBinder)
import GHC.LanguageExtensions.Type qualified as LangExt
import GHC.Rename.Module (findSplice, rnSrcDecls)
import GHC.Rename.Names (rnImports, renameRawPkgQual)
import GHC.Tc.Types (TcGblEnv(..), ImportAvails(..))
import GHC.Tc.Utils.Monad (initTcInteractive, getGblEnv, setGblEnv, failM)
import GHC.Types.Name (Name, mkInternalName)
import GHC.Types.Unique.Supply (uniqFromTag)
import GHC.Data.FastString (FastString)
import GHC.Types.Name.Set (unionNameSets)
import GHC.Parser.Header (mkPrelImports)
import GHC.Driver.Ppr (showPpr)
import GHC.Hs
import GHC.Types.Basic (Boxity (Boxed), DoPmc (SkipPmc), GenReason (OtherExpansion), Origin (Generated))
import GHC.Types.Name.Occurrence (mkVarOcc, occNameString, delFromOccEnv, mapOccEnv)
import GHC.Types.Name.Reader
  ( RdrName(Exact), isUnqual, mkRdrQual, mkRdrUnqual, rdrNameOcc
  , GlobalRdrEltX(..), IfGlobalRdrEnv, greName, globalRdrEnvElts, forceGlobalRdrEnv, emptyGlobalRdrEnv
  , ImportSpec(..), ImpDeclSpec(..), ImpItemSpec(..)
  , GlobalRdrEnv, mkGlobalRdrEnv, mkLocalVanillaGRE, Parent(NoParent)
  , plusGlobalRdrEnv, shadowNames, extendGlobalRdrEnv )
import GHC.Types.SrcLoc (SrcSpan(..), GenLocated (L), Located, getLoc, unLoc, noSrcSpan, getBufSpan, bufSpanStart, bufSpanEnd, bufPos)
import GHC.Unit.Types (interactiveUnit, mkModule)
import GHC.Types.PkgQual (RawPkgQual)
import GHC.Utils.Outputable (ppr, text, (<+>))
import GHC.Utils.Fingerprint (fingerprintByteString)
import System.Directory (canonicalizePath)
import Tidepool.TypedSegment.Types
import Tidepool.ExactHydration
  ( CapturedGeneratedImports, CapturedInterfaceInputs, capturedInterfaceInputs, capturedGeneratedScaffoldBytes, capturedGeneratedScaffoldPath
  , capturedGeneratedImportOccurrences, capturedGeneratedImportOccurrenceOrigin
  , capturedGeneratedImportSource, capturedGeneratedImportFlags, capturedGeneratedImportSyntax )
import Tidepool.ImportSyntax (capturedParsedSource)
import Tidepool.ImportSyntax.Internal
  ( DriverImportSyntax, driverParsedModule, RefinedImportSyntax, refinedParsedModule
  , refinedCapturedSyntax, capturedImportOccurrences, importOccurrenceId, importOccurrenceDescriptor
  , sameImportSourcePolicy, ImportOrigin, ImportDescriptor, describeImport )
import Tidepool.CheckedCell (ResolvedNativeSlots, applyNativeAnnotations)
import Tidepool.CheckedPrefixImports (parsedDeclarationOccurrences)
import Tidepool.QuasiQuoteOccurrences (quasiQuoteOccurrences)
import Tidepool.BashQuote
import Tidepool.ExactScope (CanonicalInterfaceAdmission, ShippedSources(..))
import Tidepool.CheckedCell.Internal (NativeParsedModule(..))
import Tidepool.ImportSyntax.Internal (mapImportPreservingSource)

-- Demand analysis borrows the root's already parsed, origin-bound capture.
-- Its private constructor adds the no-execution candidate proof required before the
-- demand renamer can load any imported interface. The source may subsequently
-- receive native type annotations, while the captured imports remain exact.
data ParsedModuleDemand = ParsedModuleDemand
  CapturedGeneratedImports ParsedSource BashSites

moduleDemandCapturedImports :: ParsedModuleDemand -> CapturedGeneratedImports
moduleDemandCapturedImports (ParsedModuleDemand captured _ _) = captured

-- Source qualification always consumes the immutable captured requests.
-- Later lexical refinement cannot create source or package import authority.
moduleImportRequests :: ParsedModuleDemand -> [(ModuleName, RawPkgQual, IsBootInterface)]
moduleImportRequests (ParsedModuleDemand captured _ _) =
  [(unLoc (ideclName declaration), ideclPkgQual declaration, ideclSource declaration)
  | L _ declaration <- hsmodImports (unLoc (capturedParsedSource (capturedGeneratedImportSyntax captured)))]

-- Typed segments add their actual plan's unique root check to the same parsed
-- module fact. A module fact alone grants no typed-item or declaration authority.
newtype ParsedSegmentDemand = ParsedSegmentDemand ParsedModuleDemand

segmentModuleDemand :: ParsedSegmentDemand -> ParsedModuleDemand
segmentModuleDemand (ParsedSegmentDemand parsed) = parsed

moduleDemandMatchesSource :: ParsedModuleDemand -> FilePath -> BS.ByteString -> Bool
moduleDemandMatchesSource (ParsedModuleDemand captured _ _) path bytes =
  capturedGeneratedScaffoldPath source == path && capturedGeneratedScaffoldBytes source == bytes
  where source = capturedGeneratedImportSource captured

-- Import decisions come from the actual matched driver. The demand renamer
-- keeps its original unexpanded declarations and native type annotations;
-- segment lowering and completed aliases never enter this projection.
projectRefinedDemandImports
  :: CapturedGeneratedImports -> DriverImportSyntax -> RefinedImportSyntax
  -> ParsedModuleDemand -> IO ParsedModuleDemand
projectRefinedDemandImports matched driver refined demand@(ParsedModuleDemand captured parsed sites) = do
  let source = capturedGeneratedImportSource matched
      admitted = pm_mod_summary (driverParsedModule driver)
      projected = refinedParsedModule refined
      actual = pm_mod_summary projected
      census syntax = [(importOccurrenceId occurrence,importOccurrenceDescriptor occurrence)
        | occurrence <- capturedImportOccurrences syntax]
      reject = throwIO ModuleDemandImportSourceMismatch
  admittedPath <- traverse canonicalizePath (ml_hs_file (ms_location admitted))
  actualPath <- traverse canonicalizePath (ml_hs_file (ms_location actual))
  capturedPath <- canonicalizePath (capturedGeneratedScaffoldPath source)
  unless (moduleDemandMatchesSource demand (capturedGeneratedScaffoldPath source)
      (capturedGeneratedScaffoldBytes source)
      && ms_hs_hash admitted == fingerprintByteString (capturedGeneratedScaffoldBytes source)
      && (unLoc <$> hsmodName (unLoc (capturedParsedSource (capturedGeneratedImportSyntax matched))))
        == Just (ms_mod_name admitted)
      && ms_mod actual == ms_mod admitted
      && ms_hsc_src actual == ms_hsc_src admitted
      && ms_hs_hash actual == ms_hs_hash admitted
      && admittedPath == Just capturedPath && actualPath == admittedPath
      && sameImportSourcePolicy (capturedGeneratedImportFlags captured) (capturedGeneratedImportFlags matched)
      && sameImportSourcePolicy (capturedGeneratedImportFlags matched) (ms_hspp_opts admitted)
      && sameImportSourcePolicy (ms_hspp_opts actual) (ms_hspp_opts admitted)
      && census (refinedCapturedSyntax refined) == census (capturedGeneratedImportSyntax matched)) reject
  let L location syntax = parsed
  pure (ParsedModuleDemand captured (L location syntax
    {hsmodImports=hsmodImports (unLoc (pm_parsed_source projected))}) sites)

-- Physical rendered-source boundaries are independent of user LINE pragmas.
-- These closed modes constrain an operand to its generated expression/type
-- slot; no additional top-level declaration can alter the checking scope.
data ObservationOperand
  = ObservationNoOperand
  | ObservationExpressionOperand
  | ObservationTypeOperand Int

validateObservationContribution :: Int -> ObservationOperand -> [String] -> ParsedModuleDemand
  -> Either String ()
validateObservationContribution prefix mode probes (ParsedModuleDemand _ parsed _) = do
  suffix <- fmap concat $ mapM classify (hsmodDecls (unLoc parsed))
  let expected = map (False,) probes ++ case mode of
        ObservationNoOperand -> []
        ObservationExpressionOperand -> [(False,"__tidepool_inspect_0")]
        ObservationTypeOperand _ -> [(True,"__tidepool_type_search_query"),(False,"__tidepool_type_search_query")]
  if sort suffix == sort expected then Right ()
    else Left "observation operand changed its generated declaration set"
  where
    issued = Set.fromList (probes ++ case mode of
      ObservationNoOperand -> []
      ObservationExpressionOperand -> ["__tidepool_inspect_0"]
      ObservationTypeOperand _ -> ["__tidepool_type_search_query"])
    physical declaration = case getBufSpan (getLocA declaration) of
      Strict.Just span' -> Right (bufPos (bufSpanStart span'),bufPos (bufSpanEnd span'))
      Strict.Nothing -> Left "observation declaration lacks a physical source boundary"
    classify declaration = do
      (start,end) <- physical declaration
      let signatureNames = case unLoc declaration of
            SigD _ (TypeSig _ names _) -> map (rdrNameOcc . unLoc) names
            _ -> []
          declared = map occNameString (signatureNames ++ parsedDeclarationOccurrences declaration)
      if end <= prefix then
        if any (`Set.member` issued) declared then Left "observation probe collides with a protected declaration"
          else pure []
        else if start < prefix
        then Left "observation declaration crosses its protected source boundary"
        else case unLoc declaration of
          SigD _ (TypeSig _ [name] _) -> pure [(True,occNameString (rdrNameOcc (unLoc name)))]
          ValD _ binding@FunBind{} -> do
            let name = occNameString (rdrNameOcc (unLoc (fun_id binding)))
            case unLoc (mg_alts (fun_matches binding)) of
              [locatedMatch] -> do
                let match = unLoc locatedMatch
                case (unLoc (m_pats match),grhssGRHSs (m_grhss match),grhssLocalBinds (m_grhss match)) of
                  (arguments,[locatedRhs],EmptyLocalBinds _) -> case unLoc locatedRhs of
                    GRHS _ [] body -> do
                      case mode of
                        ObservationExpressionOperand | name == "__tidepool_inspect_0" ->
                          case (arguments,unLoc body) of
                            ([],HsPar {}) -> pure ()
                            _ -> Left "observation expression escaped its generated slot"
                        ObservationTypeOperand valueStart | name == "__tidepool_type_search_query" ->
                          if null arguments && start == valueStart then pure ()
                            else Left "observation type changed its generated value body"
                        _ -> if Set.member name issued && length arguments == 1 then pure ()
                          else Left "observation has an unexpected value declaration"
                      pure [(False,name)]
                    _ -> Left "observation generated binder has guards"
                  _ -> Left "observation generated binder has arguments or local declarations"
              _ -> Left "observation generated binder has extra equations"
          _ -> Left "observation operand introduced a top-level declaration"

-- Native type substitution preserves the source issuer and no-execution candidate proof.
-- The same resolved annotation product must also feed final module checking.
annotateModuleDemand :: ResolvedNativeSlots -> ParsedModuleDemand -> IO ParsedModuleDemand
annotateModuleDemand annotations (ParsedModuleDemand captured parsed sites) = do
  (annotated, _) <- applyNativeAnnotations annotations parsed
  -- Only declaration types participate in demand. Retain the captured header
  -- and imports by construction, independently of the annotation traversal.
  let L location original = parsed
      declarations = hsmodDecls (unLoc annotated)
  pure (ParsedModuleDemand captured (L location original {hsmodDecls = declarations}) sites)

segmentDemandMatchesSource :: ParsedSegmentDemand -> FilePath -> BS.ByteString -> Bool
segmentDemandMatchesSource = moduleDemandMatchesSource . segmentModuleDemand

-- Classify the captured syntax once. A Bash candidate is an opaque
-- expression here, so its splice cannot be mistaken for a free-standing
-- splice in a type, pattern or declaration. Both lexical scopes must still
-- resolve the quoter to the authenticated Name.
type BashSites = [(RdrName,FastString)]

checkedQuoteSites :: ParsedSource -> Maybe BashSites
checkedQuoteSites = everythingBut (liftA2 (++))
  (mkQ (Just [],False) expression `extQ` splice)
  where
    expression :: HsExpr GhcPs -> (Maybe BashSites,Bool)
    expression (HsUntypedSplice _ (HsQuasiQuote _ name source))
      | occNameString (rdrNameOcc name) == "bash" = (Just [(name,unLoc source)],True)
    expression HsUntypedSplice{} = (Nothing,True)
    expression HsTypedSplice{} = (Nothing,True)
    expression HsTypedBracket{} = (Nothing,True)
    expression HsUntypedBracket{} = (Nothing,True)
    expression _ = (Just [],False)
    splice :: HsUntypedSplice GhcPs -> (Maybe BashSites,Bool)
    splice _ = (Nothing,True)

prepareModuleDemand :: CapturedGeneratedImports -> Either TypedSegmentFailure ParsedModuleDemand
prepareModuleDemand captured = case checkedQuoteSites parsed of
  Just sites -> Right (ParsedModuleDemand captured parsed sites)
  Nothing -> Left (ModuleDemandQuasiQuoteRejected path (map (showPpr flags) quotes))
  where
    flags = capturedGeneratedImportFlags captured
    parsed = capturedParsedSource (capturedGeneratedImportSyntax captured)
    path = capturedGeneratedScaffoldPath (capturedGeneratedImportSource captured)
    quotes = quasiQuoteOccurrences flags parsed

prepareSegmentDemand :: TypedSegmentPlan -> CapturedGeneratedImports
  -> Either TypedSegmentFailure ParsedSegmentDemand
prepareSegmentDemand plan captured = do
  parsedModule@(ParsedModuleDemand _ parsed _) <- prepareModuleDemand captured
  if roots parsed == [()]
    then Right (ParsedSegmentDemand parsedModule)
    else Left UnprovedRootAbstraction
  where
    roots parsed =
      [ () | L _ (ValD _ FunBind {fun_id=identifier}) <- hsmodDecls (unLoc parsed)
      , occNameString (rdrNameOcc (unLoc identifier)) == typedSegmentPlanRoot plan ]

-- Placeholder Names describe only the world's lexical aliases. Their exact
-- association stays with the supplied admitted binding; they never supply a type,
-- native identity or value certificate. A fixed private interactive module
-- lets NameCache share each alias across worlds without retaining per-cell
-- namespaces. The colon makes this qualifier impossible in authored syntax.
-- GHC gives each query's declarations their own module.
data SegmentDemandScope binding = SegmentDemandScope
  !GlobalRdrEnv !(Map.Map Name (String,binding))

newSegmentDemandScope :: HscEnv -> Map.Map String binding -> IO (SegmentDemandScope binding)
newSegmentDemandScope environment bindings = do
  entries <- forM (Map.toAscList bindings) $ \(alias,binding) -> do
    name <- allocateGlobalBinder (hsc_NC environment)
      (mkModule interactiveUnit (mkModuleName ":TidepoolDemand")) (mkVarOcc alias) noSrcSpan
    pure (name,(alias,binding))
  pure (SegmentDemandScope
    (mkGlobalRdrEnv [mkLocalVanillaGRE NoParent name | (name,_) <- entries])
    (Map.fromList entries))

-- An operation operand can occur through its actual qualified interface Name.
-- This adds only the reverse association; GHC still owns import and local scope.
-- The caller obtains the Name from its admitted interface, never an occurrence
-- spelling or a fabricated GRE. Repeated associations are ambiguous input facts.
associateSegmentDemandName :: Name -> String -> binding -> SegmentDemandScope binding
  -> Either TypedSegmentFailure (SegmentDemandScope binding)
associateSegmentDemandName name alias binding (SegmentDemandScope aliases bindings)
  | null alias || Map.member name bindings = Left ConflictingDemandName
  | otherwise = Right (SegmentDemandScope aliases (Map.insert name (alias,binding) bindings))

-- The successor receiver supplies only authenticated changed aliases. The
-- alias-only GRE and exact reverse associations share every untouched branch;
-- stable NameCache names avoid a namespace per logical world.
updateSegmentDemandScope :: HscEnv -> [(String,Maybe binding)] -> SegmentDemandScope binding
  -> IO (SegmentDemandScope binding)
updateSegmentDemandScope environment changes initial = foldM update initial changes
  where
    update (SegmentDemandScope aliases bindings) (alias,replacement) = do
      let occurrence = mkVarOcc alias
      name <- allocateGlobalBinder (hsc_NC environment)
        (mkModule interactiveUnit (mkModuleName ":TidepoolDemand")) occurrence noSrcSpan
      let removed = delFromOccEnv aliases occurrence
          remaining = Map.delete name bindings
      pure $ case replacement of
        Nothing -> SegmentDemandScope removed remaining
        Just binding -> SegmentDemandScope
          (extendGlobalRdrEnv removed (mkLocalVanillaGRE NoParent name))
          (Map.insert name (alias,binding) remaining)

-- GHC owns the complete module and local lexical scopes, including class
-- defaults, instance methods, constructors and record fields. All imports
-- retain their real identities and qualification. The notebook alias GREs
-- shadow imported values through the same GHC operation used by GHCi; new
-- module declarations then shadow those aliases during rnSrcDecls.
--
-- The owning admission must validate source execution policy before entry and
-- install only its actually selected source interfaces. No compiler environment
-- escapes the probe, and genuine renamer errors are never discarded.
typedSegmentInputOccurrences :: HscEnv -> SegmentDemandScope binding -> ParsedSegmentDemand
  -> IO (Either TypedSegmentFailure [(String,binding)])
typedSegmentInputOccurrences environment scope =
  moduleInputOccurrences environment scope . segmentModuleDemand

moduleInputOccurrences :: HscEnv -> SegmentDemandScope binding -> ParsedModuleDemand
  -> IO (Either TypedSegmentFailure [(String,binding)])
moduleInputOccurrences environment scope demand = do
  captured <- either throwIO pure (capturedInterfaceInputs [])
  moduleInputOccurrencesWithBash Nothing PhysicalSources environment Map.empty captured scope demand

moduleDemandHasBashQuotes :: ParsedModuleDemand -> Bool
moduleDemandHasBashQuotes (ParsedModuleDemand _ _ sites) = not (null sites)

moduleInputOccurrencesWithBash :: Maybe DemandImportCache -> ShippedSources -> HscEnv -> Map.Map (String,String) CanonicalInterfaceAdmission
  -> CapturedInterfaceInputs -> SegmentDemandScope binding -> ParsedModuleDemand
  -> IO (Either TypedSegmentFailure [(String,binding)])
moduleInputOccurrencesWithBash cache sources environment admitted capturedInterfaces scope (ParsedModuleDemand captured parsed sites) = do
  authority <- if null sites then pure Nothing else do
    issued <- resolveBashQuoteAuthority sources environment admitted capturedInterfaces
    pure (Just (issued,sites))
  let origins = map capturedGeneratedImportOccurrenceOrigin (capturedGeneratedImportOccurrences captured)
  renameDemandProbe (if null sites then (,origins) <$> cache else Nothing)
    environment scope (capturedGeneratedImportFlags captured) authority parsed

-- Unique Exact markers correlate sites across renaming without relying on
-- source spans (authored LINE pragmas may duplicate those). Marker Names are
-- probe-local and never reach the checked or prepared program.
markQuoteSites :: BashSites -> ParsedSource -> IO (ParsedSource,[Name])
markQuoteSites sites parsed = do
  markers <- forM sites $ \_ -> do
    unique <- uniqFromTag 'q'
    pure (mkInternalName unique (mkVarOcc "site") noSrcSpan)
  (marked,remaining) <- runStateT (everywhereM (mkM mark) parsed) markers
  unless (null remaining) (throwIO ModuleDemandImportSourceMismatch)
  pure (marked,markers)
  where
    mark :: HsExpr GhcPs -> StateT [Name] IO (HsExpr GhcPs)
    mark (HsUntypedSplice _ (HsQuasiQuote _ name _)) = do
      pending <- get
      case pending of
        marker:rest -> do
          put rest
          pure (HsApp noExtField
            (mkHsLam (noLocA [nlVarPat (Exact marker)]) (nlHsVar (Exact marker)))
            (nlHsVar name))
        [] -> liftIO (throwIO ModuleDemandImportSourceMismatch)
    mark other = pure other

-- A World lineage retains only the latest successful import projection. The
-- caller has already checked import provenance and installed the selected
-- homes. No alias, generated binder, renamed declaration or TcGblEnv is cached.
newtype DemandImportCache = DemandImportCache (IORef (Maybe DemandImports))

newDemandImportCache :: IO DemandImportCache
newDemandImportCache = DemandImportCache <$> newIORef Nothing

data DemandImports = DemandImports !DemandImportKey ![SrcSpan] !IfGlobalRdrEnv
  !ImportAvails !(Map.Map Module [DemandImportedBy])

data DemandImportedBy = Automatic | Explicit !ImportedModsVal !IfGlobalRdrEnv

data DemandImportKey = DemandImportKey !DynFlags !(Char,MVar OrigNameCache) !(StableName UnitState)
  ![ImportOrigin] ![(ImportDescriptor, Module, Maybe (StableName ModIface))]

sameDemandImports :: DemandImportKey -> DemandImportKey -> Bool
sameDemandImports (DemandImportKey flags names units origins imports)
    (DemandImportKey flags' names' units' origins' imports') =
  names == names' && units == units' && origins == origins' && imports == imports'
  && sameImportSourcePolicy flags flags'
  && EnumSet.toList (generalFlags flags) == EnumSet.toList (generalFlags flags')
  && EnumSet.toList (warningFlags flags) == EnumSet.toList (warningFlags flags')
  && EnumSet.toList (fatalWarningFlags flags) == EnumSet.toList (fatalWarningFlags flags')

-- Exact World forks share package state, but the current Finder may have a
-- different HOME winner. Check every occurrence, including implicit Prelude.
demandImportKey :: HscEnv -> DynFlags -> [ImportOrigin] -> [LImportDecl GhcPs]
  -> IO (Maybe DemandImportKey)
demandImportKey env flags origins imports = do
  units <- evaluate (hsc_units env) >>= makeStableName
  selected <- forM imports $ \located -> do
    let declaration = unLoc located
        requested = unLoc (ideclName declaration)
        qualifier = renameRawPkgQual (hsc_unit_env env) requested (ideclPkgQual declaration)
    case describeImport declaration of
      Right descriptor | ideclSource declaration == NotBoot -> do
        resolution <- findImportedModule env requested qualifier
        case resolution of
          Found _ owner
            | not (isHomeUnit (hsc_home_unit env) (moduleUnit owner)) ->
                pure (Just (descriptor,owner,Nothing))
            | Just home <- lookupHpt (hsc_HPT env) (moduleName owner)
            , mi_module (hm_iface home) == owner -> do
                interface <- evaluate (hm_iface home) >>= makeStableName
                pure (Just (descriptor,owner,Just interface))
          _ -> pure Nothing
      _ -> pure Nothing
  let names = hsc_NC env
  tag <- evaluate (nsUniqChar names)
  table <- evaluate (nsNames names)
  pure (DemandImportKey flags (tag,table) units origins <$> sequence selected)

-- GHC attaches the declaration and explicit item locations to the GREs.
-- A new generated file has its own coordinates, even for identical imports.
-- Duplicate locations (for example LINE mappings) cannot identify a unique
-- receiving site. In that case rebuild with GHC.
importSites :: [LImportDecl GhcPs] -> [SrcSpan]
importSites = concatMap $ \located -> getLocA located :
  case ideclImportList (unLoc located) of
    Nothing -> []
    Just (_,items) -> map getLocA (unLoc items)

relocateSites :: [SrcSpan] -> [SrcSpan] -> Maybe (SrcSpan -> SrcSpan)
relocateSites before after
  | length before /= length after = Nothing
  | length moved /= Map.size table || any invalid (zip before after) = Nothing
  | otherwise = Just relocate
  where
    invalid (RealSrcSpan{},RealSrcSpan{}) = False
    invalid (x,y) = x /= y
    moved = [(original,current) | (RealSrcSpan original _,current@RealSrcSpan{}) <- zip before after]
    table = Map.fromList moved
    relocate pos@(RealSrcSpan span' _) = Map.findWithDefault pos span' table
    relocate pos = pos

-- GREInfo is lazy and closes over an HscEnv. Strip it from both selected
-- names and diagnostic alternatives using GHC's interface representation.
freezeImports :: DemandImportKey -> [SrcSpan] -> GlobalRdrEnv -> ImportAvails -> IO (Maybe DemandImports)
freezeImports key@(DemandImportKey _ _ _ origins _) sites imported available = do
  mapM_ evaluate origins
  mapM_ evaluate sites
  owners <- traverse (mapM freeze) (imp_mods available)
  let names = forceGlobalRdrEnv imported
      -- Only GHC-issued declaration and item positions can be relocated.
      -- Check this once at issuance, including potential exports used in
      -- diagnostics, so a new provenance form falls back to rnImports.
      positions = Set.fromList [site | RealSrcSpan site _ <- sites]
      known (RealSrcSpan position _) = Set.member position positions
      known UnhelpfulSpan{} = True
      covered (ImpSpec decl item) = known (is_dloc decl) && case item of
        ImpAll -> True
        ImpSome _ position -> known position
      complete = all (all covered . gre_imp) . globalRdrEnvElts
      safe Automatic = True
      safe (Explicit user exports) = known (imv_span user) && complete exports
  if complete names && all (all safe) owners
    then Just <$> evaluate (DemandImports key sites names available {imp_mods=Map.empty} owners)
    else pure Nothing
  where
    freeze ImportedBySystem = pure Automatic
    freeze (ImportedByUser user) = evaluate (Explicit user {imv_all_exports=emptyGlobalRdrEnv}
      (forceGlobalRdrEnv (imv_all_exports user)))

restoreImports :: HscEnv -> DemandImportKey -> [SrcSpan] -> DemandImports
  -> Maybe (GlobalRdrEnv,ImportAvails)
restoreImports env key sites (DemandImports prior previous imported available owners) = do
  unless (sameDemandImports prior key) Nothing
  move <- relocateSites previous sites
  let restore = mapOccEnv (map restoreGRE)
      restoreGRE gre = gre {gre_info=lookupGREInfo env (greName gre),gre_imp=fmap restoreSpec (gre_imp gre)}
      restoreSpec (ImpSpec decl item) =
        ImpSpec decl {is_dloc=move (is_dloc decl)} (case item of
          ImpAll -> ImpAll
          ImpSome explicit loc -> ImpSome explicit (move loc))
      by Automatic = ImportedBySystem
      by (Explicit user exports) = ImportedByUser user
        {imv_span=move (imv_span user),imv_all_exports=restore exports}
  pure (restore imported,available {imp_mods=Map.map (map by) owners})

renameDemandProbe :: Maybe (DemandImportCache,[ImportOrigin]) -> HscEnv -> SegmentDemandScope binding -> DynFlags
  -> Maybe (BashQuoteAuthority,BashSites) -> ParsedSource
  -> IO (Either TypedSegmentFailure [(String,binding)])
renameDemandProbe offer environment (SegmentDemandScope aliases bindings) flags authority parsed = do
  -- The only edits permitted to the demand tree are native type slots
  -- and matched imports. Final checking reclassifies its own lowered tree.
  (marked,markers) <- case authority of
    Nothing -> pure (parsed,[])
    Just (_,sites) -> markQuoteSites sites parsed
  let probeFlags = gopt_set (gopt_unset flags Opt_HelpfulErrors) Opt_DeferOutOfScopeVariables
      probe = hscUpdateFlags (const probeFlags) environment
      syntax = unLoc marked
      imports = hsmodImports syntax
      owner = maybe (mkModuleName "Main") unLoc (hsmodName syntax)
      allImports = mkPrelImports owner noSrcSpan (xopt LangExt.ImplicitPrelude flags) imports ++ imports
      sites = importSites allImports
  timing <- readTimingEnabled
  candidate <- timeDetailPhase timing "world_demand" "import_proof" $ case offer of
    Nothing -> pure Nothing
    Just (DemandImportCache cell,origins) -> do
      key <- demandImportKey probe flags origins allImports
      previous <- readIORef cell
      forM key $ \current -> do
        restored <- evaluate (previous >>= restoreImports probe current sites)
        pure (cell,current,restored)
  (diagnostics,checked) <- initTcInteractive probe $ do
    (imported,available) <- case candidate of
      Just (_,_,Just restored) -> do
        liftIO (emitCount timing "world.cell.demand_import_hits" 1)
        pure restored
      _ -> do
        liftIO (emitCount timing "world.cell.demand_import_builds" 1)
        (_,_,reader,imports',_,_) <- timeDetailPhase timing "world_demand" "rnImports" $
          rnImports [(declaration,text "held-world demand") | declaration <- allImports]
        pure (reader,imports')
    current <- getGblEnv
    let scope = plusGlobalRdrEnv aliases (shadowNames False imported aliases)
    setGblEnv (current {tcg_rdr_env=scope,tcg_imports=available}) $ do
      (group,splice) <- findSplice (hsmodDecls syntax)
      case splice of
        Just _ -> failM
        Nothing -> pure ()
      (_,result) <- timeDetailPhase timing "world_demand" "rnSrcDecls" (rnSrcDecls group)
      pure (result,imported,available)
  case (candidate,checked) of
    (Just (cell,key,Nothing),Just (_,imported,available)) | isEmptyMessages diagnostics ->
      timeDetailPhase timing "world_demand" "retain_imports" $
        freezeImports key sites imported available >>= writeIORef cell
    _ -> pure ()
  pure $ case checked of
    Nothing -> Left (InputDemandRenameRejected (diagsFromMessages (fmap GhcTcRnMessage diagnostics)))
    Just (result,_,_) ->
      let validSites = case authority of
            Nothing -> True
            Just (issued,_) ->
              let sites = everything (++) (mkQ [] (quoteReference markers)) result
                  expected = [(marker,bashQuoteName issued) | marker <- markers]
              in sortOn fst sites == sortOn fst expected
          selected
            | Map.null bindings = []
            | otherwise = everything (++) (mkQ [] occurrence) result
          demanded = Map.fromList
            [(name,(alias,binding)) | name <- selected, Just (alias,binding) <- [Map.lookup name bindings]]
      in if not validSites
           then Left (ModuleDemandQuasiQuoteRejected "<resolved demand>" ["unproved literal Bash quoter"])
           else Right (sortOn fst (Map.elems demanded))
  where
    occurrence :: HsExpr GhcRn -> [Name]
    occurrence (HsVar _ (L _ name)) = [name]
    occurrence _ = []
    quoteReference :: [Name] -> HsExpr GhcRn -> [(Name,Name)]
    quoteReference markers (HsApp _ lambda (L _ (HsVar _ (L _ quoter))))
      | isLambda lambda =
      case filter (`elem` markers) (everything (++) (mkQ [] occurrence) lambda) of
        [marker] -> [(marker,quoter)]
        _ -> []
    quoteReference _ _ = []
    isLambda :: LHsExpr GhcRn -> Bool
    isLambda (L _ HsLam{}) = True
    isLambda (L _ (HsPar _ inner)) = isLambda inner
    isLambda _ = False

lowerModuleBashQuotes :: ShippedSources -> Map.Map (String,String) CanonicalInterfaceAdmission
  -> CapturedInterfaceInputs -> HscEnv -> ParsedModuleDemand -> NativeParsedModule -> IO NativeParsedModule
lowerModuleBashQuotes sources admitted capturedInterfaces environment (ParsedModuleDemand captured _ sites)
    native@(NativeParsedModule refined uses)
  | null sites = pure native
  | otherwise = do
      let parsed = pm_parsed_source (refinedParsedModule refined)
      unless (checkedQuoteSites parsed == Just sites) (throwIO ModuleDemandImportSourceMismatch)
      authority <- resolveBashQuoteAuthority sources environment admitted capturedInterfaces
      empty <- newSegmentDemandScope environment (Map.empty :: Map.Map String ())
      verified <- renameDemandProbe Nothing environment empty (capturedGeneratedImportFlags captured) (Just (authority,sites)) parsed
      either throwIO (const (pure ())) verified
      lowered <- mapImportPreservingSource (pure . everywhere (mkT (lower authority))) refined
      pure (NativeParsedModule lowered (unionNameSets [uses,bashQuoteNames authority]))
  where
    lower :: BashQuoteAuthority -> HsExpr GhcPs -> HsExpr GhcPs
    lower authority (HsUntypedSplice _ (HsQuasiQuote _ _ source)) = bashQuoteExpression authority (unLoc source)
    lower _ other = other

rewriteParsedSegmentRoot :: GeneratedSegmentOperations -> TypedSegmentPlan -> DynFlags -> ParsedSource -> IO ParsedSource
rewriteParsedSegmentRoot operations plan flags source = case rewriteModule of
  Left failure -> throwIO failure
  Right rewrittenSource -> pure rewrittenSource
  where
    authoredNames = parsedNames source
    generatedNames = concatMap plannedNames (typedSegmentPlanItems plan)
    collisions = generatedNames `intersect` authoredNames
    rewriteModule
      | length generatedNames /= length (nub generatedNames) = Left InvalidReservedNames
      | not (null collisions) = Left InvalidReservedNames
      | otherwise = case rewriteRoot operations flags plan source of
          Left failure -> Left failure
          Right (source', 1) -> Right source'
          Right _ -> Left UnprovedRootAbstraction

plannedNames :: TypedItemPlan -> [String]
plannedNames item = plannedItemEntry item : case plannedItemBody item of
  ActionItem step probe marker _ -> [step, probe, marker]
  LetItem marker _ -> [marker]
  ObservationItem probe -> [probe, probe ++ "_unit"]

parsedNames :: Data source => source -> [String]
parsedNames = everything (++) (mkQ [] (\name -> [occNameString (rdrNameOcc name)] :: [String]))

rewriteRoot
  :: GeneratedSegmentOperations
  -> DynFlags
  -> TypedSegmentPlan
  -> Located (HsModule GhcPs)
  -> Either TypedSegmentFailure (Located (HsModule GhcPs), Int)
rewriteRoot operations flags plan (L moduleLocation hsModule) = do
  (declarations, matches) <- foldl rewriteDeclaration (Right ([], 0)) (hsmodDecls hsModule)
  pure (L moduleLocation (hsModule { hsmodDecls = reverse declarations }), matches)
  where
    root = typedSegmentPlanRoot plan
    rewriteDeclaration result declaration = do
      (rewritten, count) <- result
      case unLoc declaration of
        ValD extension binding@FunBind { fun_id = identifier }
          | occNameString (rdrNameOcc (unLoc identifier)) == root -> do
              binding' <- rewriteBinding binding
              pure (L (getLoc declaration) (ValD extension binding') : rewritten, count + 1)
        _ -> pure (declaration : rewritten, count)

    rewriteBinding binding@FunBind{} = case unLoc (mg_alts (fun_matches binding)) of
      [locatedMatch] -> do
        let match = unLoc locatedMatch
        case (unLoc (m_pats match), grhssGRHSs (m_grhss match)) of
          ([], [locatedRhs]) -> do
            let rhs = unLoc locatedRhs
            case (rhs, grhssLocalBinds (m_grhss match)) of
              (GRHS rhsExtension [] (L _ (HsDo _ (DoExpr Nothing) statements)), EmptyLocalBinds _) -> do
                body <- rewriteStatements operations flags plan (unLoc statements)
                let rhs' = GRHS rhsExtension [] body
                    grhss' = (m_grhss match) { grhssGRHSs = [L (getLoc locatedRhs) rhs'] }
                    match' = match { m_grhss = grhss' }
                    matches' = (fun_matches binding)
                      { mg_alts = noLocA [L (getLoc locatedMatch) match'] }
                pure (binding { fun_matches = matches' })
              _ -> Left UnprovedRootAbstraction
          _ -> Left UnprovedRootAbstraction
      _ -> Left UnprovedRootAbstraction

    rewriteBinding _ = Left UnprovedRootAbstraction

rewriteStatements
  :: GeneratedSegmentOperations
  -> DynFlags
  -> TypedSegmentPlan
  -> [ExprLStmt GhcPs]
  -> Either TypedSegmentFailure (LHsExpr GhcPs)
rewriteStatements operations flags plan statements = case reverse statements of
  [] -> Left UnprovedRootAbstraction
  terminal : reversedItems -> do
    final <- terminalExpression terminal
    let items = reverse reversedItems
        planned = typedSegmentPlanItems plan
    if length items /= length planned
      then Left (UnprovedItemSequence (min (length items) (length planned)))
      else if not (consecutiveOrdinals (map plannedItemOrdinal planned))
        then Left InvalidItemOrdinals
        else lowerItems (zip planned items) final
  where
    terminalExpression (L _ statement) = case statement of
      LastStmt _ expression _ _
        | isPlainPureUnit expression -> Right (segmentPureUnit operations)
      BodyStmt _ expression _ _
        | isPlainPureUnit expression -> Right (segmentPureUnit operations)
      _ -> Left UnprovedRootAbstraction

    lowerItems [] final = Right final
    lowerItems ((item, statement) : rest) final = do
      continuation <- lowerItems rest final
      lowerItem operations flags item statement continuation

consecutiveOrdinals :: [Int] -> Bool
consecutiveOrdinals [] = True
consecutiveOrdinals (_ : []) = True
consecutiveOrdinals (first : second : rest) =
  second == first + 1 && consecutiveOrdinals (second : rest)

lowerItem
  :: GeneratedSegmentOperations
  -> DynFlags
  -> TypedItemPlan
  -> ExprLStmt GhcPs
  -> LHsExpr GhcPs
  -> Either TypedSegmentFailure (LHsExpr GhcPs)
lowerItem operations flags item (L _ statement) continuation =
  case plannedItemBody item of
    ActionItem step probe marker expectedBinders -> case statement of
      BindStmt _ pattern rhs
        | binderNames pattern == expectedBinders ->
            Right (segmentBind operations (wrapActionRhs step probe rhs)
              (lazyLambda marker (patternCase operations flags marker pattern continuation)))
      _ -> Left (UnprovedItemSequence (plannedItemOrdinal item))
    LetItem marker expectedBinders -> case statement of
      LetStmt _ local
        | localBinderNames local == expectedBinders -> do
            local' <- addUnitMarker (plannedItemOrdinal item) marker local
            Right (noLocA (HsLet noAnn local' continuation))
      _ -> Left (UnprovedItemSequence (plannedItemOrdinal item))
    ObservationItem probe -> case statement of
      BodyStmt _ rhs _ _ ->
        let checkerCall = mkHsApp (lazyLambda probe
              (mkHsApp (unqualifiedVariable "__tidepoolCellExpression") (variable probe))) (mkLHsPar rhs)
            unitContinuation = lazyLambda (probe ++ "_unit") continuation
        in Right (segmentBind operations checkerCall unitContinuation)
      _ -> Left (UnprovedItemSequence (plannedItemOrdinal item))

binderNames :: LPat GhcPs -> [String]
binderNames = map (occNameString . rdrNameOcc) . collectPatBinders CollNoDictBinders

localBinderNames :: HsLocalBinds GhcPs -> [String]
localBinderNames = map (occNameString . rdrNameOcc) . collectLocalBinders CollNoDictBinders

wrapActionRhs :: String -> String -> LHsExpr GhcPs -> LHsExpr GhcPs
wrapActionRhs step probe rhs = identity step (identity probe rhs)
  where
    identity name expression = mkHsApp (lazyLambda name (variable name)) (mkLHsPar expression)

lazyLambda :: String -> LHsExpr GhcPs -> LHsExpr GhcPs
lazyLambda name = mkHsLam (noLocA [lazyVariablePattern name])

lazyVariablePattern :: String -> LPat GhcPs
lazyVariablePattern name = noLocA (LazyPat noAnn (nlVarPat (unqualifiedName name)))

patternCase :: GeneratedSegmentOperations -> DynFlags -> String -> LPat GhcPs -> LHsExpr GhcPs -> LHsExpr GhcPs
patternCase operations flags valueName originalPattern continuation = noLocA
  (HsCase noAnn (variable valueName) alternatives)
  where
    sourceLoc = getLocA originalPattern
    failedPattern = L (getLoc originalPattern) (WildPat noExtField)
    message = showPpr flags
      (text "Pattern match failure in" <+> pprHsDoFlavour (DoExpr Nothing)
        <+> text "at" <+> ppr sourceLoc)
    failure = mkHsApps (qualifiedVariable operations "segmentFail")
      [noLocA (HsLit noExtField (mkHsString message))]
    alternatives = mkMatchGroup (Generated OtherExpansion SkipPmc)
      (noLocA [mkHsCaseAlt originalPattern continuation, mkHsCaseAlt failedPattern failure])

segmentBind :: GeneratedSegmentOperations -> LHsExpr GhcPs -> LHsExpr GhcPs -> LHsExpr GhcPs
-- GHC's parsed-expression printer preserves grouping through HsPar nodes.
-- Generated applications must retain those nodes around argument expressions.
segmentBind operations action continuation = mkHsApps (qualifiedVariable operations "segmentBind")
  [mkLHsPar action, mkLHsPar continuation]

segmentPureUnit :: GeneratedSegmentOperations -> LHsExpr GhcPs
segmentPureUnit operations = mkHsApp (qualifiedVariable operations "segmentPure") unitExpression

unitExpression :: LHsExpr GhcPs
unitExpression = noLocA (ExplicitTuple noAnn [] Boxed)

isPlainPureUnit :: LHsExpr GhcPs -> Bool
isPlainPureUnit expression = case unLoc expression of
  HsPar _ inner -> isPlainPureUnit inner
  HsApp _ function argument -> isPureName function && isUnitExpression argument
  _ -> False
  where
    isPureName function = case unLoc function of
      HsVar _ name -> isUnqual (unLoc name)
        && occNameString (rdrNameOcc (unLoc name)) == "pure"
      _ -> False
    isUnitExpression value = case unLoc value of
      HsPar _ inner -> isUnitExpression inner
      ExplicitTuple _ [] Boxed -> True
      HsVar _ name -> occNameString (rdrNameOcc (unLoc name)) == "()"
      _ -> False

unqualifiedName :: String -> RdrName
unqualifiedName = mkRdrUnqual . mkVarOcc

unqualifiedVariable :: String -> LHsExpr GhcPs
unqualifiedVariable = nlHsVar . unqualifiedName

qualifiedVariable :: GeneratedSegmentOperations -> String -> LHsExpr GhcPs
qualifiedVariable operations name = nlHsVar
  (mkRdrQual (generatedSegmentQualifier operations) (mkVarOcc name))

variable :: String -> LHsExpr GhcPs
variable = unqualifiedVariable

addUnitMarker :: Int -> String -> HsLocalBinds GhcPs -> Either TypedSegmentFailure (HsLocalBinds GhcPs)
addUnitMarker ordinal marker local = case local of
  EmptyLocalBinds _ -> Right (HsValBinds noAnn
    (ValBinds NoAnnSortKey [markerBinding] []))
  HsValBinds extension binds -> Right (HsValBinds extension
    (plusHsValBinds binds (ValBinds NoAnnSortKey [markerBinding] [])))
  HsIPBinds {} -> Left (UnprovedItemSequence ordinal)
  where
    markerBinding = mkHsVarBind noSrcSpan (unqualifiedName marker) unitExpression
