{-# LANGUAGE LambdaCase #-}

-- | Binder-name extraction for the turn/classify lanes.
--
-- Given Haskell source, parse it with GHC's own parser (NO typecheck) and
-- report the binders declarations introduce, or classify a single statement
-- as bind\/expr\/decl. The Rust runtime never parses Haskell itself; these
-- GHC-sourced names and verdicts are the only source.
module Tidepool.Binders
  ( ExportItem(..)
  , extractBindersNamed, extractBindersNamedGhc
  , exportItemName
  , declItems
    -- * Statement binders (session-eval bind-vs-expr classification)
  , TurnKind(..)
  , turnKindWireName
  , parseTurnKind
  , StmtBinders(..)
  , classifyWithFlags
  , classifyBlock
  , renderVerdictsJson
    -- * Notebook cell splitting
  , CellSourceSpan(..)
  , CellSourceItem(..)
  , CellSplitError(..)
  , renderCellSplitError, cellSplitSourceRejection
  , PragmaKind(..)
  , LocatedPragma(..)
  , LocatedImport, ImportIntent(..)
  , locatedImportSpan, locatedImportSource, locatedImportIntent, locatedImportNamespaces
  , SourcePrologue(..)
  , DeclarationSource(..)
  , CellSourcePlan(..)
  , CellStructuralDisplayTarget(..)
  , CellGenericDeclaration(..)
  , cellPlanGenericDeclarations, cellPlanStructuralDisplayTargets
  , clearDeclarationText, cellAnalysisSource
  , cellInferenceSegments
  , GeneratedInstanceFailure(..), retryCellInstancePlan
  , declarationSourceWithTemplate
  , declarationSourceWithTemplateFlags
  , renderDeclarationForTemplate
  , renderDeclarationForTemplateWithImports, locatedImportsRendering
  , splitCellWithFlags
  , CellAnalysisItem(..), CellBindingForm(..), cellStatementSource
  , CellAnalysisSourceItem(..)
  , analyzeCellWithFlags
  , analyzeCell
  , analyzeOrderedCell, analyzeOrderedCellWithFlags, analyzeOrderedCellWithImports
  , defaultParserDynFlags, templateParserFlags, sourceModuleFlags
  , renderCellCheckSource, renderCellCheckSourceWithLineOffset
  , renderCellCheckSourceWithImports
  , PreparedTypedSegmentSource, preparedTypedSegmentPlan, preparedTypedSegmentSource
  , preparedTypedSegmentTemplate, preparedTypedSegmentLineOffset, preparedTypedSegmentOperations
  , preparedTypedSegmentImports, prepareTypedSegmentSource, issueTypedSegmentScaffold
  , SegmentTemplate(..), prepareWorldTypedSegmentSource
  , CellExpressionPlan(..), ExpressionLiftPlan(..)
  , CheckedBinderPin(..)
    -- * Turn-mode template selection (--turn)
  , TemplateSelector(..)
  , templateSelectorForVerdict
  , templateSelectorWireName
    -- * Turn-mode rich result (--turn)
  , TurnOut(..)
  , BoundBinder(..)
  , ValueTier(..)
  , HostBindingAuthority(..)
  , renderAskJson
  ) where

import GHC
import qualified Data.Set as Set
import Tidepool.ExactHydration
  ( depanalSourceModules, SegmentStorage(..), GeneratedScaffoldRecipe, CheckedTemplateImports(..)
  , captureProtectedTemplateImportsAt, renderProtectedTemplateImports, generatedTypedSegmentRecipeWithImportRendering )
import GHC.Driver.Session (xopt, xopt_set, parseDynamicFilePragma)
import GHC.Utils.Outputable (showSDocOneLine, defaultSDocContext, ppr)
import GHC.LanguageExtensions (Extension(..))
import GHC.Parser (parseStatement, parseDeclaration)
import qualified GHC.Parser (parseModule)
import qualified GHC.Parser as Parser (parseImport)
import GHC.Parser.Header (getOptions)
import GHC.Parser.Lexer
  ( P, ParseResult(..)
  , Token(..)
  , getPsErrorMessages
  , initParserState
  , lexTokenStream
  , unP
  )
import GHC.Driver.Config.Parser (initParserOpts)
import GHC.Driver.Errors.Types (GhcMessage(GhcPsMessage))
import qualified GHC.Data.Strict as Strict
import GHC.Data.StringBuffer (stringToStringBuffer)
import GHC.Data.FastString (mkFastString, unpackFS)
import GHC.Types.SrcLoc
  ( mkRealSrcLoc, advanceSrcLoc, realSrcSpanStart, realSrcSpanEnd, srcLocLine
  , bufPos, bufSpanStart, getBufSpan, combineRealSrcSpans
  )
import GHC.Types.Name.Reader (rdrNameOcc)
import GHC.Types.Name.Occurrence (occNameString, isSymOcc)
import GHC.Types.Error (errorsFound)
import Control.Exception (evaluate)
import Control.Monad.IO.Class (liftIO)
import Data.Char (isSpace, isAlphaNum, toLower)
import Data.Foldable (toList)
import Data.List (foldl', intercalate, isInfixOf, isPrefixOf, nub, partition, stripPrefix)
import qualified Data.List.NonEmpty as NE
import Data.Maybe (mapMaybe)
import Data.Containers.ListUtils (nubOrd)
import Data.Text (Text)
import qualified Data.Text as T
import Data.Word (Word64)
import Tidepool.ExtractUtil (getLibdir)
import Tidepool.DiagJson (Diag(..), SourceRejection(..), diagsFromMessages, renderInspectionDiagnostics)
import Tidepool.TypedSegment.Types
  ( TypedSegmentPlan, typedSegmentPlanWithChecker, typedSegmentPlanDigest, GeneratedSegmentOperations(..)
  , SegmentChecker(..), checkerModuleName
  , TypedItemPlan(..), TypedItemPlacement(..), TypedItemBody(..) )
import Tidepool.CheckedCell
  ( renderCheckedTypeWitness, renderRequestTypeSignatures
  , CellExpressionPlan(..), ExpressionLiftPlan(..) )
import Tidepool.EffectSchema (NominalHead(..), SiteType(..), YieldSite(..))
import Tidepool.ExecutionSchema (TypeIdentity)
import Tidepool.HostBindingAuthority (HostBindingAuthority(..))
import Tidepool.Json (jsonString)
import Tidepool.Timing (timeSection, emitPhase)
import Tidepool.ImportSyntax.Internal
  ( CellSourceSpan(..), LocatedImport(..), ImportIntent(..)
  , locatedImportSpan, locatedImportSource, locatedImportIntent, locatedImportNamespaces
  , AuthoredImports(..), InheritedImports(..), ProtectedImports(..)
  , authoredImportsRendering, inheritedImportsRendering, protectedImportsRendering )
import Tidepool.TurnSource
  ( CompilerDefaultRecipe, emptyCompilerDefaultRecipe
  , captureCompilerDefaultRecipe
  , importQualifierNamespaces
  , generatedScaffoldModuleName, checkingModuleRendering, fillCheckingModule
  , ImportRendering, literalImportRendering
  , appendImportRendering, concatImportRenderings, replaceImportRendering, importRenderingSource
  , qualifyCompilerDefaultRendering, prepareDeclarationTemplateWithImports
  , renderPreparedDeclarationWithImports, preparedDeclarationImportOffset )

-- | A binder a declaration introduces.
--
-- 'EValue' is a function/value binder. 'EPattern' retains the parsed pattern
-- synonym's constructor namespace. 'EType' is a type/data head with its
-- data constructor children, so it can render as @Foo(..)@ for both export and
-- @hiding@. 'EClass' is a typeclass head with its method names, so it renders
-- as @Class(..)@ (required for instances to see the methods).
data ExportItem
  = EValue String
  | EPattern String
  | EType String [String]
  | EClass String [String]
  deriving (Eq, Show)

-- | Parse @path@ (with @includes@ on the search path) and collect the binders
-- of its top-level declarations as structured 'ExportItem's, selecting the
-- module summary by an EXACT match on @expectedModuleName@. Used by
-- @--turn@'s decl path: the caller controls the name of the scratch module it
-- just spliced and wrote (using GHC's parsed header identity), so it can demand exactly that summary. A missing match is a
-- caller wiring bug — the module just written is not the module GHC parsed —
-- and fails loudly rather than silently returning a different module's
-- binders. Parse-only: never typechecks, so a declaration that references
-- not-yet-defined names still yields its binders.
extractBindersNamed :: FilePath -> [FilePath] -> String -> IO [ExportItem]
extractBindersNamed path includes expectedModuleName = do
  libdir <- getLibdir
  runGhc (Just libdir) (extractBindersNamedGhc path includes expectedModuleName)

-- | Parse through an existing compiler capability. The operation owner keeps
-- targets and finder additions local to this attempt.
extractBindersNamedGhc :: FilePath -> [FilePath] -> String -> Ghc [ExportItem]
extractBindersNamedGhc path includes expectedModuleName = do
  dflags <- getSessionDynFlags
  _ <- setSessionDynFlags dflags { importPaths = includes }
  target <- guessTarget path Nothing Nothing
  setTargets [target]
  _ <- depanalSourceModules []
  graph <- getModuleGraph
  case filter isExpected (mgModSummaries graph) of
    (chosen : _) -> do
      pm <- parseModule chosen
      let decls = hsmodDecls (unLoc (pm_parsed_source pm))
      pure (concatMap declItems decls)
    [] -> liftIO (ioError (userError
            ("extractBindersNamed: no module named " ++ expectedModuleName
              ++ " in the parsed module graph")))
  where
    isExpected ms = moduleNameString (moduleName (ms_mod ms)) == expectedModuleName

-- | The head name an 'ExportItem' introduces — the binder for 'EValue', the
-- type/class head for 'EType'\/'EClass'. Used to derive a @--turn@ decl
-- verdict's binders from its harvested 'declItems' when the verdict itself
-- carries none (see 'TDecl's doc).
exportItemName :: ExportItem -> String
exportItemName (EValue n)   = n
exportItemName (EPattern n) = n
exportItemName (EType n _)  = n
exportItemName (EClass n _) = n

-- | The binders one top-level declaration introduces.
declItems :: LHsDecl GhcPs -> [ExportItem]
declItems ldecl = case unLoc ldecl of
  ValD _ (PatSynBind _ PSB {psb_id = name}) -> [EPattern (occStr (unLoc name))]
  ValD _ bind -> map (EValue . occStr) (collectHsBindBinders CollNoDictBinders bind)
  TyClD _ tcd -> tyClItems tcd
  _           -> []

tyClItems :: TyClDecl GhcPs -> [ExportItem]
tyClItems = \case
  DataDecl { tcdLName = n, tcdDataDefn = defn } ->
    [ EType (occStr (unLoc n)) (conNames defn) ]
  SynDecl  { tcdLName = n } -> [ EType (occStr (unLoc n)) [] ]
  ClassDecl{ tcdLName = n, tcdSigs = sigs } -> [ EClass (occStr (unLoc n)) (classMethodNames sigs) ]
  FamDecl  { tcdFam = FamilyDecl { fdLName = n } } -> [ EType (occStr (unLoc n)) [] ]

-- | Method names of a class declaration (parse-only: uses 'ClassOpSig' from
-- 'tcdSigs', not the typechecked 'classMethods').
classMethodNames :: [LSig GhcPs] -> [String]
classMethodNames sigs =
  nub [ occStr (unLoc nm)
      | lsig <- sigs
      , ClassOpSig _ _ ns _ <- [unLoc lsig]
      , nm <- ns ]

-- | Data constructor names of a data/newtype definition.
conNames :: HsDataDefn GhcPs -> [String]
conNames defn = concatMap (conDeclNames . unLoc) (toList (dd_cons defn))

conDeclNames :: ConDecl GhcPs -> [String]
conDeclNames = \case
  ConDeclH98  { con_name  = n  } -> [ occStr (unLoc n) ]
  ConDeclGADT { con_names = ns } -> map (occStr . unLoc) (toList ns)

occStr :: RdrName -> String
occStr = occNameString . rdrNameOcc

--------------------------------------------------------------------------------
-- Statement binders — the session-eval bind-vs-expr signal
--------------------------------------------------------------------------------

-- | The three mutually-exclusive shapes a session-eval turn classifies to
-- (GHC-sourced) — the verdict's wire contract. Mirrors Rust's own 'TurnKind'
-- (@tidepool/runtime/src/session/turn.rs@) exactly; kept a plain 3-value type
-- here (not a refinement of template selection — see 'TemplateSelector' for
-- that) for the same reason Rust keeps them separate.
data TurnKind = KDecl | KBind | KExpr
  deriving (Eq, Show)

-- | The wire-name string every JSON verdict's @kind@ field and the
-- @--turn-verdict@ CLI argument both use. Mirrors Rust's
-- @turn_kind_wire_name@ byte for byte.
turnKindWireName :: TurnKind -> String
turnKindWireName KDecl = "decl"
turnKindWireName KBind = "bind"
turnKindWireName KExpr = "expr"

-- | Parse a wire-name string back into a 'TurnKind' — used by
-- @--turn-verdict@, where the Rust caller forwards its own already-classified
-- 'TurnKind' verbatim (via 'turnKindWireName'), so an unrecognized string
-- here means version skew. Fails loudly rather than silently defaulting,
-- mirroring Rust's own @parse_one_verdict@ read of the extract's classify
-- JSON, which rejects an unrecognized @kind@ the same way.
parseTurnKind :: String -> TurnKind
parseTurnKind "decl" = KDecl
parseTurnKind "bind" = KBind
parseTurnKind "expr" = KExpr
parseTurnKind s      = error ("unrecognized turn kind: " ++ s)

-- | The result of classifying one session-eval turn. @sbKind@ is 'KBind' when
-- the turn statement introduces binders (@x <- e@ / @let x = e@), 'KExpr' for
-- a bare expression (@BodyStmt@). @sbBinders@ are the bound names (GHC-sourced),
-- empty for an expr turn. The Rust runtime picks the wrap template + the bind
-- path from this signal — it never parses Haskell itself. @sbDeclItems@ are
-- the structured export facts from that same parse; signatures and non-decl
-- turns carry none.
data StmtBinders = StmtBinders
  { sbKind      :: TurnKind
  , sbBinders   :: [String]
  , sbDeclItems :: [ExportItem]
  } deriving (Eq, Show)

-- | One source item in a notebook cell. A pragma owns its token. Source
-- fragments keep their original columns and interior text; preceding items
-- on a shared line become column-preserving spaces.
data CellSourceItem = CellSourceItem
  { cellSourceSpan :: CellSourceSpan
  , cellSourceText :: String
  -- | The rendered operator text (e.g. @"."@, @"$"@, or @"`elem`"@) when this
  -- item's last non-comment token is an infix operator with nothing after it
  -- in the item. 'Nothing' when the item's last token is anything else,
  -- including when a trailing operator is followed by more of the same item
  -- on a later line (a legitimate multi-line operator chain).
  , cellSourceDanglingOperator :: Maybe String
  } deriving (Eq, Show)

data CellSplitError
  = CellLexFailure
  | CellStatementParseFailure CellSourceSpan
  | CellStatementDiagnostics (NE.NonEmpty Diag)
  | CellPrologueFailure CellSourceSpan String
  | CellHeaderFailure String
  | CellDanglingOperatorFailure CellSourceSpan String
  | CellUnsupportedLocalFixity CellSourceSpan
  deriving (Eq, Show)

cellSplitSourceRejection :: CellSplitError -> SourceRejection
cellSplitSourceRejection (CellStatementDiagnostics diagnostics) = SourceDiagnostics (NE.toList diagnostics)
cellSplitSourceRejection failure = SourceRejection (renderCellSplitError failure)

renderCellSplitError :: CellSplitError -> String
renderCellSplitError CellLexFailure = "<cell>:1:1: GHC could not lex the notebook cell"
renderCellSplitError (CellStatementDiagnostics diagnostics) = renderInspectionDiagnostics (NE.toList diagnostics)
renderCellSplitError (CellStatementParseFailure sourceSpan) =
  "<cell>:" ++ show (cellStartLine sourceSpan) ++ ":" ++ show (cellStartColumn sourceSpan)
    ++ ": GHC could not parse the notebook statement list"
renderCellSplitError (CellPrologueFailure sourceSpan message) =
  "<cell>:" ++ show (cellStartLine sourceSpan) ++ ":" ++ show (cellStartColumn sourceSpan)
    ++ ": " ++ message
renderCellSplitError (CellDanglingOperatorFailure sourceSpan operatorText) =
  "<cell>:" ++ show (cellEndLine sourceSpan) ++ ":" ++ show (cellEndColumn sourceSpan)
    ++ ": cell ends with a dangling operator `" ++ operatorText
    ++ "`: remove it or supply its right operand"
renderCellSplitError (CellUnsupportedLocalFixity sourceSpan) =
  "<cell>:" ++ show (cellStartLine sourceSpan) ++ ":" ++ show (cellStartColumn sourceSpan)
    ++ ": local fixity cannot cross prepared item boundaries; put the operator and its fixity in an authored declaration group"
renderCellSplitError (CellHeaderFailure message) =
  "cell check template header: " ++ message

data PragmaKind = LanguagePragma | OptionsGhcPragma
  deriving (Eq, Show)

data LocatedPragma = LocatedPragma
  { locatedPragmaKind :: PragmaKind
  , locatedPragmaSpan :: CellSourceSpan
  , locatedPragmaSource :: String
  } deriving (Eq, Show)

data SourcePrologue = SourcePrologue
  { prologuePragmas :: [LocatedPragma]
  , prologueImports :: [LocatedImport]
  , prologueCompilerDefault :: CompilerDefaultRecipe
  } deriving (Eq, Show)

data DeclarationSource = DeclarationSource
  { declarationPrologue :: SourcePrologue
  , declarationBody :: String
  } deriving (Eq, Show)

data CellSourcePlan = CellSourcePlan
  { cellPlanPrologue :: SourcePrologue
  , cellPlanItems :: [CellAnalysisItem]
  , cellPlanStructuralDisplayAlias :: String
  } deriving (Eq, Show)

data CellGenericDeclaration = CellGenericDeclaration
  { genericDeclarationTarget :: String
  , genericDeclarationSource :: String
  } deriving (Eq, Show)

data CellStructuralDisplayTarget = CellStructuralDisplayTarget
  { structuralDisplayTargetName :: String
  , structuralDisplayTargetApplication :: String
  } deriving (Eq, Show)

-- Each declaration run owns its companions. An intervening action can put
-- two declarations with the same name in different inference environments.
-- Keep the original receipt text until that run becomes a checking segment.
data CellItemText
  = SubmittedText String
  | DeclarationText String [CellGenericDeclaration] [CellStructuralDisplayTarget] InstanceRendering
  deriving (Eq, Show)

data InstanceRendering = AuthoredOnly | IncludeInstances String
  deriving (Eq, Show)

cellAnalysisSource :: CellAnalysisItem -> String
cellAnalysisSource item = case cellItemText item of
  SubmittedText text -> text
  DeclarationText text _ _ AuthoredOnly -> text
  DeclarationText text generics targets (IncludeInstances qualifier) ->
    text ++ concatMap genericDeclarationSource generics
         ++ concatMap (structuralDisplayInstance qualifier) targets

cellPlanGenericDeclarations :: CellSourcePlan -> [CellGenericDeclaration]
cellPlanGenericDeclarations = itemGenerics . cellPlanItems

itemGenerics :: [CellAnalysisItem] -> [CellGenericDeclaration]
itemGenerics items =
  [ declaration | DeclarationText _ declarations _ _ <- map cellItemText items
                , declaration <- declarations ]

cellPlanStructuralDisplayTargets :: CellSourcePlan -> [CellStructuralDisplayTarget]
cellPlanStructuralDisplayTargets = itemDisplays . cellPlanItems

itemDisplays :: [CellAnalysisItem] -> [CellStructuralDisplayTarget]
itemDisplays items =
  [ target | DeclarationText _ _ targets _ <- map cellItemText items, target <- targets ]

-- The separate declaration checker imports the issued module. Preserve
-- receipt coordinates without redeclaring either its source or instances.
clearDeclarationText :: CellAnalysisItem -> CellAnalysisItem
clearDeclarationText item
  | isDeclaration item = item {cellItemText = SubmittedText ""}
  | otherwise = item

isDeclaration :: CellAnalysisItem -> Bool
isDeclaration = (== KDecl) . sbKind . cellAnalysisVerdict

includeInstances :: CellSourcePlan -> CellSourcePlan
includeInstances plan = plan {cellPlanItems = map render (cellPlanItems plan)}
  where
    render item = case cellItemText item of
      DeclarationText source generics targets _ -> item
        { cellItemText = DeclarationText source generics targets (IncludeInstances (cellPlanStructuralDisplayAlias plan)) }
      SubmittedText _ -> item

-- The parser has grouped adjacent authored declarations. A prologue has
-- its own reserved original. Executable runs receive whole-do inference.
cellInferenceSegments :: CellSourcePlan -> [CellSourcePlan]
cellInferenceSegments plan = runs (cellPlanItems plan)
  where
    runs [] = []
    runs (item : rest)
      | isDeclaration item = includeInstances (plan {cellPlanItems = [item]}) : runs rest
      | otherwise =
          let (same, remaining) = span (not . isDeclaration) rest
           in plan {cellPlanItems = item : same} : runs remaining

data GeneratedInstanceFailure
  = GenericDuplicate String
  | UnsupportedGeneric String
  | StructuralDisplayCompanionDuplicate String
  deriving (Eq, Ord, Show)

-- An existing Generic can serve the generated Display. A type GHC cannot
-- derive Generic for must lose both companions in the same retry.
retryCellInstancePlan :: [GeneratedInstanceFailure] -> CellSourcePlan -> CellSourcePlan
retryCellInstancePlan failures plan = plan {cellPlanItems = map omit (cellPlanItems plan)}
  where
    rejected = Set.fromList failures
    keep duplicate name = duplicate name `Set.notMember` rejected
      && UnsupportedGeneric name `Set.notMember` rejected
    omit item = case cellItemText item of
      DeclarationText source declarations targets rendering ->
        item { cellItemText = DeclarationText source
          (filter (keep GenericDuplicate . genericDeclarationTarget) declarations)
          (filter (keep StructuralDisplayCompanionDuplicate . structuralDisplayTargetName) targets) rendering }
      SubmittedText _ -> item

structuralDisplayInstance :: String -> CellStructuralDisplayTarget -> String
structuralDisplayInstance qualifier target =
  let applied = structuralDisplayTargetApplication target
  in "\ninstance {-# OVERLAPPABLE #-} " ++ qualifier ++ ".GDisplay (" ++ qualifier ++ ".Rep "
    ++ applied ++ ") => " ++ qualifier ++ ".Display " ++ applied
    ++ " where\n  displayTree = " ++ qualifier ++ ".genericDisplayTree\n"

emptyPrologue :: SourcePrologue
emptyPrologue = SourcePrologue [] [] emptyCompilerDefaultRecipe

spanToCellSpan :: SrcSpan -> CellSourceSpan
spanToCellSpan (RealSrcSpan sourceSpan _) = realCellSpan sourceSpan
spanToCellSpan _ = CellSourceSpan 1 1 1 1

realCellSpan :: RealSrcSpan -> CellSourceSpan
realCellSpan sourceSpan = CellSourceSpan
  (srcSpanStartLine sourceSpan) (srcSpanStartCol sourceSpan)
  (srcSpanEndLine sourceSpan) (srcSpanEndCol sourceSpan)

cellEffectiveFlags :: DynFlags -> String -> String -> IO (Either CellSplitError DynFlags)
cellEffectiveFlags initial = cellHeaderFlags (foldl' xopt_set initial stmtExtensions)

-- A generated module executes with its actual header options. Classification
-- defaults only widen the parser and must not become execution-policy facts.
sourceModuleFlags :: DynFlags -> String -> IO (Either CellSplitError DynFlags)
sourceModuleFlags initial source = cellHeaderFlags initial source ""

cellHeaderFlags :: DynFlags -> String -> String -> IO (Either CellSplitError DynFlags)
cellHeaderFlags defaults template source = do
  let (templateMessages, templateOptions) =
        getOptions (initParserOpts defaults) (stringToStringBuffer template) "<cell-template>"
  if errorsFound templateMessages
    then pure (Left (CellHeaderFailure "GHC could not read template options"))
    else do
      (templateFlags, templateLeftovers, templateFlagMessages) <-
        parseDynamicFilePragma defaults templateOptions
      if errorsFound templateFlagMessages || not (null templateLeftovers)
        then pure (Left (CellHeaderFailure "GHC rejected template options"))
        else do
          let (sourceMessages, sourceOptions) =
                getOptions (initParserOpts templateFlags) (stringToStringBuffer source) "<cell>"
              optionSpan = case sourceOptions of
                L sourceSpan _ : _ -> spanToCellSpan sourceSpan
                [] -> CellSourceSpan 1 1 1 1
          if errorsFound sourceMessages
            then pure (Left (CellPrologueFailure optionSpan "GHC could not read cell options"))
            else do
              (effective, leftovers, sourceFlagMessages) <-
                parseDynamicFilePragma templateFlags sourceOptions
              if errorsFound sourceFlagMessages || not (null leftovers)
                then pure (Left (CellPrologueFailure optionSpan "GHC rejected cell options"))
                else if xopt Cpp effective || gopt Opt_Pp effective
                  || any (isPrefixOf "-pgmF" . unLoc) (templateOptions ++ sourceOptions)
                  then pure (Left (CellPrologueFailure optionSpan
                    "CPP and custom preprocessors are unsupported in notebook cells"))
                  else if any (\flag -> gopt flag effective)
                    [Opt_DeferTypeErrors, Opt_DeferTypedHoles, Opt_DeferOutOfScopeVariables]
                    then pure (Left (CellPrologueFailure optionSpan
                      "notebook cells must reject type errors, typed holes, and missing names before execution"))
                    else pure (Right effective)

collectPrologue
  :: DynFlags
  -> [LexicalItem]
  -> Either CellSplitError (SourcePrologue, [CellAnalysisSourceItem], [LexicalItem])
collectPrologue flags = go emptyPrologue [] False
  where
    go prologue headers _ [] = finish prologue headers []
    go prologue headers seenImport items@(line : rest) =
      case lexicalHeader line of
        CellPragma pragma | not seenImport ->
          go prologue { prologuePragmas = pragma : prologuePragmas prologue }
            (item : headers) seenImport rest
        CellImport ->
          case unP Parser.parseImport
            (initParserState (initParserOpts flags)
              (stringToStringBuffer (cellSourceText item))
              (mkRealSrcLoc (mkFastString "<cell>")
                (cellStartLine (cellSourceSpan item)) 1)) of
            PFailed _ -> Left (CellPrologueFailure (cellSourceSpan item)
              "GHC could not parse this import declaration")
            POk _ parsed ->
              let imported = LocatedImport
                    (spanToCellSpan (getLocA parsed))
                    (showSDocOneLine defaultSDocContext (ppr (unLoc parsed)))
                    (AuthoredSourceImport (unLoc (ideclName (unLoc parsed)))
                      (ideclPkgQual (unLoc parsed)))
                    (importQualifierNamespaces (unLoc parsed))
               in go prologue { prologueImports = imported : prologueImports prologue }
                    (item : headers) True rest
        _ -> finish prologue headers items
      where item = lexicalSource line

    finish prologue headers items =
      case mapMaybe latePrologueItem items of
        late : _ -> Left (CellPrologueFailure (cellSourceSpan late)
          "cell pragmas and imports must precede declarations and statements")
        [] -> Right
          ( prologue { prologuePragmas = reverse (prologuePragmas prologue)
                     , prologueImports = reverse (prologueImports prologue) }
          , zipWith headerItem (reverse headers) [0..]
          , items )

    latePrologueItem line = case lexicalHeader line of
      CellBody -> Nothing
      _ -> Just (lexicalSource line)

    headerItem item ordinal = CellAnalysisSourceItem
      { cellAnalysisSourceOrdinal = ordinal
      , cellAnalysisSourceSpan = cellSourceSpan item
      , cellAnalysisSourceKind = KDecl
      }

-- A template's imports establish column-one layout. An indented first
-- declaration needs an explicit separator there. Spend one space of the
-- column padding so GHC still reports the authored start.
topLevelDeclaration :: String -> String
topLevelDeclaration (' ' : rest) = ';' : rest
topLevelDeclaration source = source

-- | One GHC-classified item of a notebook cell. The source and span always
-- refer to the submitted cell; generated checking scaffolds never become the
-- public coordinate system.
data CellBindingForm = ActionBinding | LetBinding | RecursiveBinding
  deriving (Eq, Show)

data CellAnalysisItem = CellAnalysisItem
  { cellAnalysisSpan :: CellSourceSpan
  , cellItemText :: CellItemText
  , cellStatementBounds :: Maybe (Int, Int)
  , cellAnalysisVerdict :: StmtBinders
  , cellAnalysisSourceItems :: [CellAnalysisSourceItem]
  , cellAnalysisPrologueOnly :: Bool
  , cellAnalysisBindingForm :: Maybe CellBindingForm
  } deriving (Eq, Show)

-- A complete line can include empty statement separators. Keep the complete
-- source and span in the receipt. Only the standalone statement parser needs
-- those separators blanked, outside GHC's own statement span.
cellStatementSource :: CellAnalysisItem -> String
cellStatementSource item = case cellStatementBounds item of
  Nothing -> source
  Just (start,end) ->
    let (before,fromStart) = splitAt start source
        (statement,after) = splitAt (end - start) fromStart
     in map blankSeparator before ++ statement ++ map blankSeparator after
  where
    source = cellAnalysisSource item
    blankSeparator ';' = ' '
    blankSeparator character = character

-- | One original source item retained beneath its execution item. Declaration
-- items are compiled as one group, but receipts still need their individual
-- ordinals and spans.
data CellAnalysisSourceItem = CellAnalysisSourceItem
  { cellAnalysisSourceOrdinal :: Int
  , cellAnalysisSourceSpan :: CellSourceSpan
  , cellAnalysisSourceKind :: TurnKind
  } deriving (Eq, Show)

-- | Diagnostic post-zonk type and nominal heads captured during whole-cell
-- checking. Native signatures supply the authority for generated annotations.
data CheckedBinderPin = CheckedBinderPin
  { checkedPinKey :: String
  , checkedPinType :: String
  , checkedPinHeads :: [NominalHead]
  } deriving (Eq, Show)

-- | Split and classify a cell in one GHC session. Classification is deliberately
-- separate from execution: callers may reject the complete cell before any
-- declaration or effect is committed.
analyzeCellWithFlags
  :: DynFlags
  -> String
  -> String
  -> IO (Either CellSplitError CellSourcePlan)
analyzeCellWithFlags = analyzeCellWithGrouping False []

analyzeCellWithGrouping
  :: Bool -> [LocatedImport] -> DynFlags -> String -> String -> IO (Either CellSplitError CellSourcePlan)
analyzeCellWithGrouping ordered inherited dflags template source = do
  flags <- cellEffectiveFlags dflags template source
  pure $ do
    effective <- flags
    defaults <- either (Left . CellHeaderFailure) Right (captureCompilerDefaultRecipe effective template)
    lexical <- lexCell effective source
    (prologue, headerItems, body) <- collectPrologue effective lexical
    statements <- concat <$> traverse (refineExecutableSourceItems effective) body
    -- Retained declaration imports are part of the next cell's namespace.
    let genericAlias = freshAlias "TidepoolCompilerGeneric" (template ++ source)
        displayAlias = freshAlias "TidepoolCompilerDisplay" (template ++ source)
    classified <- traverse (uncurry (classify effective genericAlias)) (zip [length headerItems..] statements)
    let grouped = groupDeclarations headerItems classified
        generatedImports =
          [ LocatedImport (CellSourceSpan 1 1 1 1) ("import qualified GHC.Generics as " ++ genericAlias) ProtectedCompilerImport
              [mkModuleName "GHC.Generics", mkModuleName genericAlias]
          | not (null (itemGenerics grouped)) ] ++
          [ LocatedImport (CellSourceSpan 1 1 1 1) ("import qualified Tidepool.Inspection.Display as " ++ displayAlias) ProtectedCompilerImport
              [mkModuleName "Tidepool.Inspection.Display", mkModuleName displayAlias]
          | not (null (itemDisplays grouped)) ]
        plan = CellSourcePlan
          { cellPlanPrologue = prologue
              { prologueImports = prologueImports prologue ++ generatedImports
              , prologueCompilerDefault = defaults }
          , cellPlanItems = grouped
          , cellPlanStructuralDisplayAlias = displayAlias
          }
    pure (if ordered then plan else includeInstances plan)
  where
    freshAlias candidate authoredSource
      | mkModuleName candidate `Set.member` inheritedNamespaces
          || candidate `isInfixOf` authoredSource = freshAlias (candidate ++ "X") authoredSource
      | otherwise = candidate
    inheritedNamespaces = Set.fromList (concatMap locatedImportNamespaces inherited)
    -- A KExpr item is spliced into a synthesized left section by
    -- 'renderExecutable' (wrapped as @(\x -> ...) (\n <item> \n)@), so a
    -- trailing dangling operator that would otherwise be a clear syntax
    -- error instead becomes a legal, meaningless left section — GHC then
    -- reports a confusing type error over the whole expression instead of
    -- the real problem. Reject it here, before any such wrapping, with a
    -- diagnostic that names the actual operator. Other verdicts (KBind,
    -- KDecl) are spliced without an enclosing section and are not at risk.
    classify effective qualifier ordinal (fragment, parsed) =
      let item = positionedExecutableSource fragment
          verdict = parsedBinders parsed
       in if ordered && sbKind verdict /= KDecl && statementHasLocalFixity effective fragment
        then Left (CellUnsupportedLocalFixity (cellSourceSpan item))
        else case (sbKind verdict, cellSourceDanglingOperator item) of
          (KExpr, Just operatorText) ->
            Left (CellDanglingOperatorFailure (cellSourceSpan item) operatorText)
          _ -> Right CellAnalysisItem
              { cellAnalysisSpan = cellSourceSpan item
              , cellItemText = companionText effective qualifier (cellSourceText item) (parsedDeclarations parsed)
              , cellStatementBounds = case fragment of
                  CompleteSourceLine _ bounds -> bounds
                  ParsedStatementSpan {} -> Nothing
              , cellAnalysisVerdict = verdict
              , cellAnalysisSourceItems =
                  [ CellAnalysisSourceItem
                      { cellAnalysisSourceOrdinal = ordinal
                      , cellAnalysisSourceSpan = cellSourceSpan item
                      , cellAnalysisSourceKind = sbKind verdict
                      }
                  ]
              , cellAnalysisPrologueOnly = False
              , cellAnalysisBindingForm = parsedForm parsed
              }
    groupDeclarations headerItems classified =
      if ordered
        then (if null headerItems then [] else [declarationGroup headerItems []])
          ++ orderedRuns classified
        else case partition isDeclaration classified of
          ([], executable) | null headerItems -> executable
          (declarations, executable) -> declarationGroup headerItems declarations : executable
    orderedRuns [] = []
    orderedRuns remaining@(item : rest)
      | isDeclaration item =
          let (declarations, tailItems) = span isDeclaration remaining
           in declarationGroup [] declarations : orderedRuns tailItems
      | otherwise = item : orderedRuns rest
    declarationGroup headerItems declarations =
      case headerItems ++ concatMap cellAnalysisSourceItems declarations of
        [] -> error "declarationGroup requires a source item"
        sourceItems@(firstSource : _) ->
          let firstSpan = cellAnalysisSourceSpan firstSource
              lastSpan' = foldl
                (\_ sourceItem -> cellAnalysisSourceSpan sourceItem)
                firstSpan sourceItems
              verdicts = map cellAnalysisVerdict declarations
           in CellAnalysisItem
            { cellAnalysisSpan = CellSourceSpan
                { cellStartLine = cellStartLine firstSpan
                , cellStartColumn = cellStartColumn firstSpan
                , cellEndLine = cellEndLine lastSpan'
                , cellEndColumn = cellEndColumn lastSpan'
                }
            , cellItemText = DeclarationText (concatMap locatedDeclaration declarations)
                (itemGenerics declarations) (itemDisplays declarations) AuthoredOnly
            , cellStatementBounds = Nothing
            , cellAnalysisVerdict = declarationVerdict verdicts
            , cellAnalysisSourceItems = sourceItems
            , cellAnalysisPrologueOnly = not (null headerItems) && null declarations
            , cellAnalysisBindingForm = Nothing
            }
    locatedDeclaration item =
      "{-# LINE " ++ show (cellStartLine (cellAnalysisSpan item))
      ++ " \"<cell>\" #-}\n"
      ++ topLevelDeclaration (cellAnalysisSource item)
      ++ if null (cellAnalysisSource item)
          || last (cellAnalysisSource item) == '\n'
        then ""
        else "\n"

-- The origin of the first source character differs between a complete lexical
-- line and an exact parsed statement span. Preserve that distinction until the
-- parser issues the position-preserving source consumed by both renderers.
data ExecutableSourceFragment
  = CompleteSourceLine LexicalItem (Maybe (Int,Int))
  | ParsedStatementSpan CellSourceSpan String

positionedExecutableSource :: ExecutableSourceFragment -> CellSourceItem
positionedExecutableSource (CompleteSourceLine line _) = lexicalSource line
positionedExecutableSource (ParsedStatementSpan sourceSpan source) = CellSourceItem
  { cellSourceSpan = sourceSpan
  , cellSourceText = replicate (cellStartColumn sourceSpan - 1) ' ' ++ source
  , cellSourceDanglingOperator = Nothing
  }

-- A physical source slice can contain several explicit do statements. GHC's
-- statement-list parser owns their boundaries, including nested layout and
-- quotations; classification consumes those same parsed statements.
refineExecutableSourceItems :: DynFlags -> LexicalItem
  -> Either CellSplitError [(ExecutableSourceFragment, ParsedTurn)]
refineExecutableSourceItems flags line
  | sbKind (parsedBinders classification) == KDecl = complete Nothing
  | otherwise = case statements of
      [authored] -> do
        bounds <- case getLocA authored of
          RealSrcSpan span' _ | elem ';' source -> do
            start <- sourceOffset (realSrcSpanStart span')
            end <- sourceOffset (realSrcSpanEnd span')
            pure (Just (start,end))
          _ -> pure Nothing
        complete bounds
      [] -> parseFailure
      multiple -> traverse refine multiple
  where
    item = lexicalSource line
    source = cellSourceText item
    classification = classifyParsedTurn flags source (StatementList statements)
    complete bounds = Right [(CompleteSourceLine line bounds, classification)]
    parsed = unP parseStatement state
    statements = case parsed of
      POk _ (L _ (BodyStmt _ (L _ (HsDo _ (DoExpr Nothing) body)) _ _)) ->
        case reverse (unLoc body) of
          terminal : reversed | isSyntheticTerminal terminal -> reverse reversed
          _ -> []
      _ -> []
    parseFailure = case cellSourceDanglingOperator item of
      Just operatorText -> Left (CellDanglingOperatorFailure (cellSourceSpan item) operatorText)
      Nothing | PFailed failed <- parsed
              , Just diagnostics <- NE.nonEmpty (mapMaybe authoredDiagnostic
                  (diagsFromMessages (GhcPsMessage <$> getPsErrorMessages failed))) ->
          Left (CellStatementDiagnostics diagnostics)
      Nothing -> Left (CellStatementParseFailure (cellSourceSpan item))
    -- The parser may point at the synthetic terminal for incomplete input.
    -- Expose only diagnostics inside the same token span as the authored item.
    baseLine = cellStartLine (cellSourceSpan item) - srcLocLine sourceLocation
    authoredDiagnostic diagnostic = do
      ("<cell>", sl, sc, el, ec) <- dFile diagnostic
      let CellSourceSpan firstLine firstCol lastLine lastCol = cellSourceSpan item
      if (firstLine, firstCol) <= (sl + baseLine, sc) && (el + baseLine, ec) <= (lastLine, lastCol)
        then Just diagnostic { dFile = Just ("<cell>", sl + baseLine, sc, el + baseLine, ec) }
        else Nothing
    -- The synthetic terminal permits a final bind or let in the parser-only
    -- wrapper. It is removed from the authored statement inventory.
    wrapperPrefix = "do {\n"
    initialLocation = mkRealSrcLoc (mkFastString "<cell>") 1 1
    sourceLocation = foldl' advanceSrcLoc initialLocation wrapperPrefix
    wrapped = wrapperPrefix ++ source ++ "\n; ()\n}"
    state = initParserState (initParserOpts flags) (stringToStringBuffer wrapped)
      initialLocation
    terminalLocation = foldl' advanceSrcLoc
      sourceLocation (source ++ "\n; ")
    isSyntheticTerminal statement = case getLocA statement of
      RealSrcSpan span' _ -> realSrcSpanStart span' == terminalLocation
      _ -> False
    refine statement = case getLocA statement of
      RealSrcSpan span' _ -> do
        start <- sourceOffset (realSrcSpanStart span')
        end <- sourceOffset (realSrcSpanEnd span')
        let authored = ParsedStatementSpan
                (CellSourceSpan
                  (baseLine + srcSpanStartLine span') (srcSpanStartCol span')
                  (baseLine + srcSpanEndLine span') (srcSpanEndCol span'))
                (take (end - start) (drop start source))
        if end <= start then Left CellLexFailure
          else Right (authored, classifyParsedTurn flags
            (cellSourceText (positionedExecutableSource authored)) (StatementList [statement]))
      _ -> Left CellLexFailure
    sourceOffset target = go 0 sourceLocation source
      where
        go offset location remaining
          | location == target = Right offset
          | otherwise = case remaining of
              character : rest -> go (offset + 1) (advanceSrcLoc location character) rest
              [] -> Left CellLexFailure

-- Companion eligibility is a projection of the same accepted declaration
-- AST that issued the names. A structural Display requires both Generic
-- and the recipe's permission to use an undecidable instance constraint.
companionText :: DynFlags -> String -> String -> [GenericTarget] -> CellItemText
companionText flags qualifier source targets
  | not (xopt StandaloneDeriving flags) || null targets = SubmittedText source
  | otherwise = DeclarationText source (map generic targets) displays AuthoredOnly
  where
    generic target = CellGenericDeclaration (targetName target)
      ("deriving instance " ++ qualifier ++ ".Generic " ++ targetApplication target ++ "\n")
    displays = [CellStructuralDisplayTarget (targetName target) (targetApplication target)
               | xopt UndecidableInstances flags, target <- targets]

data GenericTarget = GenericTarget
  { targetName :: String
  , targetApplication :: String
  }

genericTarget :: LHsDecl GhcPs -> Maybe GenericTarget
genericTarget declaration = case unLoc declaration of
  TyClD _ DataDecl { tcdLName = name, tcdTyVars = variables, tcdDataDefn = definition }
    | eligibleDataDefinition definition ->
        let typeName = occStr (unLoc name)
            appliedName = if isSymOcc (rdrNameOcc (unLoc name)) then "(" ++ typeName ++ ")" else typeName
            variableSource = showSDocOneLine defaultSDocContext (ppr variables)
            application = "(" ++ unwords (appliedName : words variableSource) ++ ")"
         in Just (GenericTarget typeName application)
  _ -> Nothing

eligibleDataDefinition :: HsDataDefn GhcPs -> Bool
eligibleDataDefinition HsDataDefn
  { dd_ctxt = Nothing
  , dd_cType = Nothing
  , dd_cons = constructors
  } = all eligibleConstructor (toList constructors)
eligibleDataDefinition _ = False

eligibleConstructor :: LConDecl GhcPs -> Bool
eligibleConstructor constructor = case unLoc constructor of
  ConDeclH98 { con_forall = False, con_ex_tvs = [], con_mb_cxt = Nothing } -> True
  _ -> False

analyzeCell :: String -> String -> IO (Either CellSplitError CellSourcePlan)
analyzeCell template source = do
  analyzeCellUsing False template source

analyzeOrderedCell :: String -> String -> IO (Either CellSplitError CellSourcePlan)
analyzeOrderedCell = analyzeCellUsing True

analyzeOrderedCellWithFlags :: DynFlags -> String -> String -> IO (Either CellSplitError CellSourcePlan)
analyzeOrderedCellWithFlags = analyzeOrderedCellWithImports []

-- | Inherited imports reserve their parsed namespaces without becoming fresh
-- authored or protected imports in this plan. Issuance and re-admission must
-- supply the same held lexical surface before compiler companions are named.
analyzeOrderedCellWithImports :: [LocatedImport] -> DynFlags -> String -> String
  -> IO (Either CellSplitError CellSourcePlan)
analyzeOrderedCellWithImports = analyzeCellWithGrouping True

analyzeCellUsing :: Bool -> String -> String -> IO (Either CellSplitError CellSourcePlan)
analyzeCellUsing ordered template source = do
  libdir <- getLibdir
  runGhc (Just libdir) $ do
    dflags <- getSessionDynFlags
    liftIO (analyzeCellWithGrouping ordered [] dflags template source)

-- | Obtain the parser defaults for one request. Parse-only operations need
-- 'DynFlags', not a live compiler session; request owners can share this value
-- across several such operations.
templateParserFlags :: DynFlags -> String -> IO (Either CellSplitError DynFlags)
templateParserFlags flags template = cellEffectiveFlags flags template ""

defaultParserDynFlags :: IO DynFlags
defaultParserDynFlags = do
  libdir <- getLibdir
  runGhc (Just libdir) getSessionDynFlags

-- | Extract the same located header for a declaration turn without
-- reclassifying the already-checked declaration body.
declarationSourceWithTemplate
  :: String -> String -> IO (Either CellSplitError DeclarationSource)
declarationSourceWithTemplate template source = do
  libdir <- getLibdir
  runGhc (Just libdir) $ do
    dflags <- getSessionDynFlags
    liftIO (declarationSourceWithTemplateFlags dflags template source)

declarationSourceWithTemplateFlags
  :: DynFlags -> String -> String -> IO (Either CellSplitError DeclarationSource)
declarationSourceWithTemplateFlags dflags template source = do
  flags <- cellEffectiveFlags dflags template source
  pure $ do
    effective <- flags
    defaults <- either (Left . CellHeaderFailure) Right (captureCompilerDefaultRecipe effective template)
    lexical <- lexCell effective source
    (prologue, _, bodyItems) <- collectPrologue effective lexical
    let blank char = if char == '\n' then '\n' else ' '
        body = case map lexicalSource bodyItems of
          [] -> map blank source
          first : rest ->
            let before = lineOffset source (cellStartLine (cellSourceSpan first))
             in map blank (take before source) ++ topLevelDeclaration (cellSourceText first)
                  ++ concatMap cellSourceText rest
    pure (DeclarationSource (prologue { prologueCompilerDefault = defaults }) body)

renderDeclarationForTemplate :: String -> DeclarationSource -> Either String String
renderDeclarationForTemplate template source =
  importRenderingSource . fst <$> renderDeclarationForTemplateWithImports template source

locatedImportsRendering :: [LocatedImport] -> ImportRendering
locatedImportsRendering = concatImportRenderings . map render
  where
    render imported = case locatedImportIntent imported of
      AuthoredSourceImport _ _ -> authoredImportsRendering (AuthoredImports source)
      InheritedLexicalImport -> inheritedImportsRendering (InheritedImports source)
      ProtectedCompilerImport -> protectedImportsRendering (ProtectedImports source)
      where source = locatedImportSource imported ++ "\n"

renderDeclarationForTemplateWithImports :: String -> DeclarationSource -> Either String (ImportRendering,Int)
renderDeclarationForTemplateWithImports template source = do
  let (beforeModule, afterModule) = break moduleHeader (lines template)
  case afterModule of
    [] -> Left "declaration template has no module header"
    _ ->
      let pragmas = concatMap ((++ "\n") . locatedPragmaSource)
            (prologuePragmas (declarationPrologue source))
          imports = locatedImportsRendering (prologueImports (declarationPrologue source))
          withPragmas = unlines beforeModule ++ pragmas ++ unlines afterModule
       in do
          prepared <- prepareDeclarationTemplateWithImports (prologueCompilerDefault (declarationPrologue source))
            (concatMap locatedImportNamespaces (prologueImports (declarationPrologue source))) imports withPragmas
          Right (renderPreparedDeclarationWithImports prepared (declarationBody source),
            length (filter (== '\n') pragmas) + preparedDeclarationImportOffset prepared)
  where
    moduleHeader line = "module " `isPrefixOf` dropWhile isSpace line

-- | Fill the runtime-authored whole-cell template. The template owns imports,
-- the exact effect row, and expression admissibility; this function places
-- GHC-classified source and reserves the parsed rewrite's item names.
--
-- The two literal placeholders are intentionally the entire template
-- vocabulary. Missing or duplicate placeholders are rejected by the worker
-- entry point before compilation.
-- The parser's original statement form chooses the capture origin. Neither
-- renderer nor runtime parses Haskell again to distinguish a let from a bind.
data PreparedTypedSegmentSource = PreparedTypedSegmentSource
  { preparedTypedSegmentPlan :: TypedSegmentPlan
  , preparedTypedSegmentSource :: String
  , preparedTypedSegmentTemplate :: String
  , preparedTypedSegmentLineOffset :: Int
  , preparedTypedSegmentOperations :: GeneratedSegmentOperations
  , preparedTypedSegmentImports :: ImportRendering
  , preparedSegmentStorage :: SegmentStorage
  }

-- Only the renderer knows whether the source includes a body. A standalone
-- module can also use the shipped expression checker.
issueTypedSegmentScaffold :: DynFlags -> PreparedTypedSegmentSource -> FilePath -> String -> IO GeneratedScaffoldRecipe
issueTypedSegmentScaffold flags source path owner = do
  let protected = preparedTypedSegmentTemplate source
      storage = preparedSegmentStorage source
  imports <- either fail pure (captureProtectedTemplateImportsAt "{{CELL_IMPORTS}}" flags protected)
  mapped <- either fail pure (renderProtectedTemplateImports (preparedTypedSegmentLineOffset source) imports)
  case storage of
    FileSegment -> writeFile path (preparedTypedSegmentSource source)
    ResidentSegment -> pure ()
  generatedTypedSegmentRecipeWithImportRendering storage (preparedTypedSegmentOperations source) flags
    (CheckedTemplateImports [] []) mapped protected (preparedTypedSegmentImports source) path owner >>= either fail pure

prepareTypedSegmentSource :: SegmentTemplate -> CellSourcePlan -> String
  -> [(Int, TypedItemPlacement)] -> Either String PreparedTypedSegmentSource
prepareTypedSegmentSource template sourcePlan reservation slots =
  snd <$> renderTypedSegment StandaloneSegment template sourcePlan reservation slots

data SegmentTemplate = BodyTemplate String | ResidentHeader String

-- Standalone probes also exercise the shipped checker under the ordinary
-- module frontend. Only a resident World owns a separate statement plan.
data SegmentContext = StandaloneSegment | WorldSegment

-- The World identity includes the sealed source plan. Resident cells keep
-- their statements in that plan and render only the support module. The final
-- TidepoolScaffold_<hex> name cannot introduce a reserved __tidepool_segment_
-- identifier or TidepoolResume qualifier, so the same freshness decisions hold.
prepareWorldTypedSegmentSource :: [String] -> SegmentTemplate -> CellSourcePlan -> String
  -> [(Int, TypedItemPlacement)] -> Either String (String,PreparedTypedSegmentSource)
prepareWorldTypedSegmentSource fields checking sourcePlan reservation slots = do
  (protected,canonical) <- renderTypedSegment WorldSegment checking sourcePlan reservation slots
  let owner = generatedScaffoldModuleName (fields ++ [reservation,preparedTypedSegmentSource canonical])
  template <- fillCheckingModule owner protected
  source <- fillCheckingModule owner (preparedTypedSegmentImports canonical)
  pure (owner,canonical { preparedTypedSegmentTemplate=importRenderingSource template
                        , preparedTypedSegmentSource=importRenderingSource source
                        , preparedTypedSegmentImports=source })

-- Private helpers avoid authored syntax, including capture companions.
renderTypedSegment :: SegmentContext -> SegmentTemplate -> CellSourcePlan -> String
  -> [(Int, TypedItemPlacement)] -> Either String (ImportRendering,PreparedTypedSegmentSource)
renderTypedSegment context rendering sourcePlan reservation slots = do
  let template = case rendering of
        BodyTemplate body -> body
        ResidentHeader header -> header
      items = cellPlanItems sourcePlan
      occupied = template ++ concatMap cellAnalysisSource items
      fresh candidate | candidate `isInfixOf` occupied = fresh (candidate ++ "X")
                      | otherwise = candidate
      root = fresh "__tidepool_segment_check"
      reserve role ordinal = fresh ("__tidepool_segment_" ++ role ++ "_" ++ show ordinal)
      namespaces = concatMap locatedImportNamespaces (prologueImports (cellPlanPrologue sourcePlan))
      freshQualifier candidate
        | mkModuleName candidate `elem` namespaces || candidate `isInfixOf` template =
            freshQualifier (candidate ++ "X")
        | otherwise = mkModuleName candidate
      qualifier = freshQualifier "TidepoolResume"
  if length slots /= length items || any ((== KDecl) . sbKind . cellAnalysisVerdict) items
    then Left "typed segment reservations do not cover one executable parser segment"
    else pure ()
  planned <- sequence
    [ let names = sbBinders (cellAnalysisVerdict item)
          entry = reserve "item" ordinal
       in case (sbKind (cellAnalysisVerdict item), cellAnalysisBindingForm item, placement) of
        (KBind, Just LetBinding, ValuePlacement generation) -> Right (TypedItemPlan ordinal entry (ValuePlacement generation)
          (LetItem (reserve "let" ordinal) names))
        (KBind, Just ActionBinding, ValuePlacement generation) -> Right (TypedItemPlan ordinal entry (ValuePlacement generation)
          (ActionItem (reserve "step" ordinal) (reserve "probe" ordinal) (reserve "match" ordinal) names))
        (KBind, Just RecursiveBinding, ValuePlacement generation) -> Right (TypedItemPlan ordinal entry (ValuePlacement generation)
          (ActionItem (reserve "step" ordinal) (reserve "probe" ordinal) (reserve "match" ordinal) names))
        (KExpr, Nothing, ExpressionPlacement) ->
          Right (TypedItemPlan ordinal entry ExpressionPlacement (ObservationItem (reserve "probe" ordinal)))
        _ -> Left "typed segment reservation differs from its parser statement form"
    | (item, (ordinal, placement)) <- zip items slots ]
  let (checker,checkerImport) = case rendering of
        BodyTemplate _ -> (LocalChecker,"")
        ResidentHeader _
          | any ((== ExpressionPlacement) . plannedItemPlacement) planned ->
              let alias = freshQualifier "TidepoolExpression"
              in (ShippedChecker alias, "import qualified " ++ checkerModuleName ++ " as " ++ moduleNameString alias ++ "\n")
          | otherwise -> (BindingsOnly,"")
  plan <- either (Left . show) Right (typedSegmentPlanWithChecker checker reservation root planned)
  protected <- replaceOnce "{{CELL_PRAGMAS}}"
    "{{CELL_PRAGMAS}}\n{-# LANGUAGE PackageImports #-}" template
    >>= replaceOnce "{{CELL_IMPORTS}}"
      ("import qualified \"tidepool-resume\" Tidepool.Internal.Resume as " ++ moduleNameString qualifier ++ "\n" ++ checkerImport ++ "{{CELL_IMPORTS}}")
  tracked <- case context of
    StandaloneSegment -> pure (literalImportRendering protected)
    WorldSegment -> checkingModuleRendering protected
  (storage, rendered, generatedLineOffset) <- case (context,rendering) of
    (WorldSegment,ResidentHeader _) -> do
      (header, offset) <- renderCellPrologueWithImports tracked (cellPlanPrologue sourcePlan)
      pure (ResidentSegment, header, offset)
    _ -> do
      (body, offset) <- renderCellSourceWithImports False tracked sourcePlan
      renamed <- replaceImportRendering "__tidepool_cell_check ::" (literalImportRendering (root ++ " ::")) body
        >>= replaceImportRendering "__tidepool_cell_check =" (literalImportRendering (root ++ " ="))
      pure (FileSegment, renamed, offset)
  let sealed = appendImportRendering rendered (literalImportRendering
        ("\n-- tidepool-typed-segment-plan-v2 " ++ typedSegmentPlanDigest plan ++ "\n"))
  pure (tracked,PreparedTypedSegmentSource plan (importRenderingSource sealed) protected generatedLineOffset
    (GeneratedSegmentOperations qualifier) sealed storage)

renderCellCheckSource :: String -> CellSourcePlan -> Either String String
renderCellCheckSource template plan = fst <$> renderCellCheckSourceWithLineOffset template plan

renderCellCheckSourceWithLineOffset :: String -> CellSourcePlan -> Either String (String,Int)
renderCellCheckSourceWithLineOffset = renderCellSourceWithLineOffset True

renderCellCheckSourceWithImports :: String -> CellSourcePlan -> Either String (ImportRendering,Int)
renderCellCheckSourceWithImports = renderCellSourceWithImports True . literalImportRendering

renderCellSourceWithLineOffset :: Bool -> String -> CellSourcePlan -> Either String (String,Int)
renderCellSourceWithLineOffset checking template plan = do
  (rendered, offset) <- renderCellSourceWithImports checking (literalImportRendering template) plan
  pure (importRenderingSource rendered, offset)

renderCellPrologueWithImports :: ImportRendering -> SourcePrologue -> Either String (ImportRendering,Int)
renderCellPrologueWithImports template prologue = do
  let pragmas = concatMap ((++ "\n") . locatedPragmaSource) (prologuePragmas prologue)
      imports = locatedImportsRendering (prologueImports prologue)
  withPragmas <- replaceImportRendering "{{CELL_PRAGMAS}}" (literalImportRendering pragmas) template
  withImports <- replaceImportRendering "{{CELL_IMPORTS}}" imports withPragmas
  (prepared, defaultLineOffset) <- qualifyCompilerDefaultRendering (prologueCompilerDefault prologue)
    (concatMap locatedImportNamespaces (prologueImports prologue)) withImports
  pure (prepared, length (filter (== '\n') pragmas) + defaultLineOffset)

renderCellSourceWithImports :: Bool -> ImportRendering -> CellSourcePlan -> Either String (ImportRendering,Int)
renderCellSourceWithImports checking template plan = do
  (prepared, offset) <- renderCellPrologueWithImports template (cellPlanPrologue plan)
  withDecls <- replaceImportRendering "{{CELL_DECLS}}" (literalImportRendering declarations) prepared
  renderedBody <- body
  rendered <- replaceImportRendering "{{CELL_BODY}}" (literalImportRendering renderedBody) withDecls
  pure (rendered, offset)
  where
    items = cellPlanItems plan
    declarations = concat
      [ linePragma item ++ cellAnalysisSource item ++ trailingNewline (cellAnalysisSource item)
      | item <- items
      , sbKind (cellAnalysisVerdict item) == KDecl
      ]
    executable =
      [ (index, item)
      | (index, item) <- zip [(0 :: Int)..] items
      , sbKind (cellAnalysisVerdict item) /= KDecl
      ]
    body = case executable of
      [] -> Right "pure ()\n"
      values -> (++ "\n") . intercalate "\n; " <$> mapM renderExecutable values

    renderExecutable (_, item) | not checking =
      Right (linePragma item ++ cellAnalysisSource item ++ trailingNewline (cellAnalysisSource item))
    renderExecutable (index, item) =
      let prefix = if sbKind (cellAnalysisVerdict item) == KExpr then "" else linePragma item
      in (prefix ++) <$> case cellAnalysisVerdict item of
        StmtBinders KBind binders _ ->
          if null binders
            then Right (cellAnalysisSource item ++ trailingNewline (cellAnalysisSource item))
            else do
              let aliases = map (renderAlias index) binders
              Right
                ( cellAnalysisSource item
                ++ trailingNewline (cellAnalysisSource item)
                ++ "; let { "
                ++ intercalate "; " aliases
                ++ " }\n"
                )
        StmtBinders KExpr _ _ ->
          Right
            ( "(\\__tidepool_cell_expr_" ++ show index ++ " -> __tidepoolCellExpression __tidepool_cell_expr_" ++ show index ++ ") (\n"
            ++ linePragma item
            ++ cellAnalysisSource item
            ++ trailingNewline (cellAnalysisSource item)
            ++ ")\n"
            )
        StmtBinders KDecl _ _ -> Right ""

    renderAlias index binder =
      pinKey index binder ++ " = " ++ binder

    linePragma item =
      "{-# LINE " ++ show (cellStartLine (cellAnalysisSpan item)) ++ " \"<cell>\" #-}\n"
    pinKey index binder = "__tidepool_cell_pin_" ++ show index ++ "_" ++ binder
    trailingNewline text = if null text || last text == '\n' then "" else "\n"


replaceOnce :: String -> String -> String -> Either String String
replaceOnce needle replacement haystack =
  case breakOn needle haystack of
    Nothing -> Left ("cell check template is missing " ++ needle)
    Just (before, after)
      | needle `isInfixOf` after ->
          Left ("cell check template contains " ++ needle ++ " more than once")
      | otherwise -> Right (before ++ replacement ++ after)

breakOn :: Eq a => [a] -> [a] -> Maybe ([a],[a])
breakOn needle = go []
  where
    go _ [] = Nothing
    go prefix rest
      | needle `isPrefixOf` rest =
          Just (reverse prefix, drop (length needle) rest)
      | char : more <- rest = go (char : prefix) more

-- | Split off leading pragmas, then start an item at each column-one token
-- on a later line. GHC's lexer decides which newlines are inside strings,
-- quasiquotes, comments, and pragmas.
--
-- This function only establishes lexical source items. Declaration grouping
-- and statement/expression classification remain separate GHC parser steps.
splitCellWithFlags :: DynFlags -> String -> Either CellSplitError [CellSourceItem]
splitCellWithFlags dflags source = map lexicalSource <$> lexCell dflags source

-- Project the header and local fixity facts while the original tokens and
-- spans are available. Neither source receipts nor the prologue keep them.
data LexicalItem = LexicalItem
  { lexicalSource :: CellSourceItem
  , lexicalHeader :: CellHeader
  , lexicalHasFixity :: !Bool
  }

data CellHeader = CellPragma LocatedPragma | CellImport | CellBody

cellHeader :: (RealSrcSpan, Token) -> CellHeader
cellHeader (_, ITimport) = CellImport
cellHeader (sourceSpan, ITblockComment raw _)
  | Just rest <- stripPrefix "{-#" raw =
      let pragma kind = CellPragma (LocatedPragma kind (realCellSpan sourceSpan) raw)
          -- GHC's file-header pragma names are case insensitive and OPTIONS
          -- is an alias of OPTIONS_GHC. Retain the submitted spelling.
          keyword = takeWhile (\c -> isAlphaNum c || c == '_') (dropWhile isSpace rest)
       in case map toLower keyword of
            "language" -> pragma LanguagePragma
            "options" -> pragma OptionsGhcPragma
            "options_ghc" -> pragma OptionsGhcPragma
            _ -> CellBody
cellHeader _ = CellBody

lexCell :: DynFlags -> String -> Either CellSplitError [LexicalItem]
lexCell dflags source =
  case lexTokenStream (initParserOpts dflags) (stringToStringBuffer source) location of
    PFailed _ -> Left CellLexFailure
    POk _ tokens -> leading tokens
  where
    location = mkRealSrcLoc (mkFastString "<cell>") 1 1

    realTokenSpan (L (RealSrcSpan realSpan _) token)
      | ordinaryComment token = Nothing
      | srcSpanStartLine realSpan /= srcSpanEndLine realSpan
          || srcSpanStartCol realSpan /= srcSpanEndCol realSpan =
          Just (realSpan, token)
    realTokenSpan _ = Nothing

    ordinaryComment (ITlineComment _ _) = True
    ordinaryComment (ITblockComment raw _) = not ("{-#" `isPrefixOf` raw)
    ordinaryComment _ = False

    -- A pragma owns just its token. The next material token can be on the
    -- same line, indented, or follow a multi-line comment. Its BufPos indexes
    -- decoded characters in the original String; its column expands tabs.
    leading [] = Right []
    leading (token : rest) = case realTokenSpan token of
      Nothing -> leading rest
      Just lead@(firstSpan, _)
        | header@(CellPragma pragma) <- cellHeader lead ->
            let item = CellSourceItem (locatedPragmaSpan pragma) (locatedPragmaSource pragma) Nothing
             in (LexicalItem item header False :) <$> leading rest
        | Strict.Just buffer <- getBufSpan (getLoc token) ->
            let material = lead : mapMaybe realTokenSpan rest
                remaining = replicate (srcSpanStartCol firstSpan - 1) ' '
                  ++ drop (bufPos (bufSpanStart buffer)) source
             in Right $ case boundaries 0 Nothing material of
                  [] -> []
                  start : more -> slice start more remaining material
        | otherwise -> Left CellLexFailure

    -- GHC supplies tokens in source order. A parenthesized statement can
    -- continue in column one, and a comment never starts an item.
    boundaries :: Int -> Maybe Int -> [(RealSrcSpan, Token)] -> [Int]
    boundaries _ _ [] = []
    boundaries depth previous ((tokenSpan, token) : rest)
      | previous == Nothing || (depth == 0 && srcSpanStartCol tokenSpan == 1 && Just line > previous) =
          line : boundaries nextDepth (Just line) rest
      | otherwise = boundaries nextDepth previous rest
      where
        line = srcSpanStartLine tokenSpan
        nextDepth = case token of
          IToparen -> depth + 1
          ITcparen -> max 0 (depth - 1)
          _ -> depth

    -- Advance both cursors together. Offsets are relative to the unconsumed
    -- suffix, so neither tokens nor Unicode source prefixes are rescanned.
    slice start (next : rest) remaining tokens =
      let (here, later) = span ((< next) . srcSpanStartLine . fst) tokens
          (text, suffix) = splitAt (lineOffset remaining (next - start + 1)) remaining
       in sourceItem text here (slice next rest suffix later)
    slice _ [] remaining tokens = sourceItem remaining tokens []

    sourceItem _ [] rest = rest
    sourceItem text material@(lead@(firstSpan, _) : _) rest =
      let lastSpan = foldl' (\_ (tokenSpan, _) -> tokenSpan) firstSpan material
          item = CellSourceItem
            { cellSourceSpan = realCellSpan (combineRealSrcSpans firstSpan lastSpan)
            , cellSourceText = text
            , cellSourceDanglingOperator = trailingOperatorText (reverse material)
            }
       in LexicalItem item (cellHeader lead) (any (fixityToken . snd) material) : rest

-- Offset of a one-based source line. Callers only supply lines from GHC spans.
lineOffset :: String -> Int -> Int
lineOffset source targetLine = go 1 0 source
  where
    go line offset _ | line == targetLine = offset
    go _ offset [] = offset
    go line offset ('\n' : rest) = go (line + 1) (offset + 1) rest
    go line offset (_ : rest) = go line (offset + 1) rest

-- | Whether an item's REVERSED token list ends with an infix operator that
-- has nothing after it: a plain symbolic operator (@.@, @$@, @<>@, ...) or a
-- backquoted identifier (@`elem`@). @reversedItemTokens@ is the item's own
-- tokens (not the whole cell's) in reverse source order, so the head is the
-- item's last token and the second element, when present, is its
-- second-to-last.
--
-- Deliberately narrow: a trailing operator followed by more of the same item
-- on a later line is not the item's LAST token, so it never reaches here —
-- 'splitCellWithFlags' only calls this on the tokens already isolated to one
-- item.
trailingOperatorText :: [(RealSrcSpan, Token)] -> Maybe String
trailingOperatorText reversedItemTokens = case reversedItemTokens of
  (_, ITbackquote) : (_, nameToken) : _
    | Just name <- backquotedOperandText nameToken -> Just ("`" ++ name ++ "`")
  (_, token) : _ -> symbolicOperatorText token
  [] -> Nothing
  where
    backquotedOperandText = \case
      ITvarid fastString -> Just (unpackFS fastString)
      ITconid fastString -> Just (unpackFS fastString)
      ITqvarid (qualifier, fastString) -> Just (unpackFS qualifier ++ "." ++ unpackFS fastString)
      ITqconid (qualifier, fastString) -> Just (unpackFS qualifier ++ "." ++ unpackFS fastString)
      _ -> Nothing

    symbolicOperatorText = \case
      ITvarsym fastString -> Just (unpackFS fastString)
      ITconsym fastString -> Just (unpackFS fastString)
      ITqvarsym (qualifier, fastString) -> Just (unpackFS qualifier ++ "." ++ unpackFS fastString)
      ITqconsym (qualifier, fastString) -> Just (unpackFS qualifier ++ "." ++ unpackFS fastString)
      -- '.' lexes as its own reserved token (disambiguated from module
      -- qualification by the lexer, which folds a qualifier straight into
      -- 'ITqvarid'/'ITqvarsym' with no separate '.'), but it is still the
      -- ordinary composition operator wherever it stands alone.
      ITdot -> Just "."
      _ -> Nothing

-- | Which wrapper template a verdict selects — a refinement of 'TurnKind': a
-- 'KBind' verdict maps to one of two distinct template shapes depending on
-- whether it actually binds a name (a discarding bind, @_ <- e@, runs for
-- effect and discards, so it needs its own wrapper). Mirrors Rust's own
-- 'TemplateSelector' (@tidepool/runtime/src/session/turn.rs@).
data TemplateSelector = SDecl | SBind | SBindDiscard | SExpr
  deriving (Eq, Show)

-- | Compute the selector a verdict maps to — total over every 'TurnKind',
-- mirroring Rust's @TemplateSelector::for_verdict@.
templateSelectorForVerdict :: TurnKind -> [String] -> TemplateSelector
templateSelectorForVerdict KDecl _       = SDecl
templateSelectorForVerdict KBind []      = SBindDiscard
templateSelectorForVerdict KBind (_ : _) = SBind
templateSelectorForVerdict KExpr _       = SExpr

-- | The wire-name string the extract's @--turn-template <kind>=<file>@ keys
-- its template lookup on. Mirrors Rust's @TemplateSelector::wire_name@ byte
-- for byte.
templateSelectorWireName :: TemplateSelector -> String
templateSelectorWireName SDecl        = "decl"
templateSelectorWireName SBind        = "bind"
templateSelectorWireName SBindDiscard = "binddiscard"
templateSelectorWireName SExpr        = "expr"

-- | The standalone and notebook paths share GHC syntax classification.
-- Standalone turns use the interactive extension defaults.
classifyWithFlags :: DynFlags -> String -> StmtBinders
classifyWithFlags dflags0 src =
  classifyWithFlagsExact (foldl' xopt_set dflags0 stmtExtensions) src

classifyWithFlagsExact :: DynFlags -> String -> StmtBinders
classifyWithFlagsExact dflags src = parsedBinders (classifyParsedTurn dflags src StandaloneTurn)

data ParsedTurn = ParsedTurn
  { parsedBinders :: StmtBinders
  , parsedForm :: Maybe CellBindingForm
  , parsedDeclarations :: [GenericTarget]
  }

-- The notebook already parsed the statement list to establish authored
-- boundaries. A failed list parse alone cannot distinguish declarations
-- from expressions that GHC also admits as implicit declaration splices.
data StatementInput
  = StandaloneTurn
  | StatementList [LStmt GhcPs (LHsExpr GhcPs)]

-- Binding statements need no declaration parse. A signature such as
-- @x :: T@ wins over its expression parse, while @f x@ remains an
-- expression even though GHC accepts it as a declaration splice. Only
-- a potential declaration batch needs the headerless module parser.
classifyParsedTurn :: DynFlags -> String -> StatementInput -> ParsedTurn
classifyParsedTurn dflags src input
  | Just stmt <- stmtRes, isBindStmt stmt =
      let binders = map occStr (collectLStmtBinders CollNoDictBinders stmt)
          form = case unLoc stmt of
            BindStmt{} -> Just ActionBinding
            LetStmt{} -> Just LetBinding
            RecStmt{} -> Just RecursiveBinding
            _ -> Nothing
       in ParsedTurn (StmtBinders KBind binders []) form []
  | Just decl <- declRes, Just verdict <- declNameVerdict decl =
      declarations [decl] verdict
  | Just _ <- stmtRes = expression
  -- A headerless module can hold a signature and equations. A trailing
  -- application parses as a splice and must not turn a cell into a batch.
  | Nothing <- declRes
  , Just parsed <- modRes
  , decls@(_ : _ : _) <- hsmodDecls (unLoc parsed)
  , Just verdicts <- traverse declNameVerdict decls =
      declarations decls (declarationVerdict verdicts)
  | Just decl <- declRes, Nothing <- standalone =
      declarations [decl] (StmtBinders KDecl [] (declItems decl))
  | otherwise = expression
  where
    expression = ParsedTurn (StmtBinders KExpr [] []) Nothing []
    declarations decls verdict = ParsedTurn verdict Nothing (mapMaybe genericTarget decls)
    declRes = parse parseDeclaration
    modRes = parse GHC.Parser.parseModule
    popts = initParserOpts dflags
    loc = mkRealSrcLoc (mkFastString "<turn>") 1 1
    buf = stringToStringBuffer src
    parse :: P a -> Maybe a
    parse parser = case unP parser (initParserState popts buf loc) of
      POk _ value -> Just value
      PFailed _ -> Nothing
    standalone = parse parseStatement
    stmtRes = case input of
      StandaloneTurn -> standalone
      StatementList [authored] -> Just authored
      StatementList _ -> Nothing

-- A local fixity affects later statements in a do segment but is not part of
-- the type-only Val interface. Refuse it before whole-cell admission rather
-- than reparse a later prepared item with a different associativity.
statementHasLocalFixity :: DynFlags -> ExecutableSourceFragment -> Bool
statementHasLocalFixity _ (CompleteSourceLine line _) = lexicalHasFixity line
-- A semicolon-separated fragment owns only part of the lexical item.
statementHasLocalFixity flags fragment = case lexTokenStream (initParserOpts flags)
    (stringToStringBuffer (cellSourceText (positionedExecutableSource fragment)))
    (mkRealSrcLoc (mkFastString "<turn>") 1 1) of
  POk _ tokens -> any (fixityToken . unLoc) tokens
  PFailed _ -> False

fixityToken :: Token -> Bool
fixityToken ITinfix = True
fixityToken ITinfixl = True
fixityToken ITinfixr = True
fixityToken _ = False

-- | Classify a whole BLOCK of turns with one parser-defaults session, then run
-- 'classifyWithFlags' once per item against those 'DynFlags'. This IS a whole
-- timed unit — the @--classify@ CLI mode — so unlike
-- the substep it DOES take the timing flag and emit its own phases:
-- @startup@ around 'getLibdir', @ghc_session@ around 'getSessionDynFlags',
-- and @classify@ around the N forced parses (one phase for the whole batch,
-- not one per item). No @typecheck@ phase — that name was always a misnomer
-- for a step that runs no typecheck, and it leaves with the unit that
-- originated it rather than being carried forward here.
classifyBlock :: Bool -> [String] -> IO [StmtBinders]
classifyBlock timing srcs = do
  (libdir, startupMs) <- timeSection getLibdir
  emitPhase timing "startup" startupMs
  runGhc (Just libdir) $ do
    (dflags, sessionMs) <- timeSection getSessionDynFlags
    liftIO (emitPhase timing "ghc_session" sessionMs)
    (sbs, classifyMs) <- timeSection (liftIO (mapM (evaluate . classifyWithFlags dflags) srcs))
    liftIO (emitPhase timing "classify" classifyMs)
    pure sbs

declarationVerdict :: [StmtBinders] -> StmtBinders
declarationVerdict verdicts = StmtBinders KDecl
  (nubOrd (concatMap sbBinders verdicts)) (concatMap sbDeclItems verdicts)

-- | Whether a parsed statement introduces binders (@BindStmt@/@LetStmt@) rather
-- than being a bare expression (@BodyStmt@).
isBindStmt :: LStmt GhcPs (LHsExpr GhcPs) -> Bool
isBindStmt lstmt = case unLoc lstmt of
  BodyStmt{} -> False
  _          -> True

-- A binderless value declaration may be an implicit expression splice.
-- A data or class declaration remains a declaration without value binders.
declNameVerdict :: LHsDecl GhcPs -> Maybe StmtBinders
declNameVerdict ldecl = case unLoc ldecl of
  SigD _ sig  -> Just (StmtBinders KDecl (sigBinders sig) [])
  TyClD _ _   -> Just (StmtBinders KDecl [] (declItems ldecl))
  ValD _ bind -> case map occStr (collectHsBindBinders CollNoDictBinders bind) of
    []    -> Nothing
    names -> Just (StmtBinders KDecl names (declItems ldecl))
  _           -> Nothing

-- | The names a signature declares (@f, g :: T@ → @["f","g"]@). Only the
-- name-bearing signature forms matter for a session turn.
sigBinders :: Sig GhcPs -> [String]
sigBinders (TypeSig _ names _)      = map (occStr . unLoc) names
sigBinders (ClassOpSig _ _ names _) = map (occStr . unLoc) names
sigBinders _                        = []

-- | Language extensions enabled for the parse-only statement classify. Broad
-- enough to cover the surface the eval template accepts (lambda-case, tuple
-- sections, block arguments, …) so a real turn classifies instead of failing to
-- parse and silently falling back to @"expr"@.
stmtExtensions :: [Extension]
stmtExtensions =
  [ LambdaCase, TupleSections, BlockArguments, MultiWayIf
  , OverloadedStrings, ScopedTypeVariables, TypeApplications
  , BangPatterns, ViewPatterns, OverloadedRecordDot
  -- QuasiQuotes: parse-only — a `[fmt|…|]` splice inside a bind turn must
  -- CLASSIFY as a bind (the quote is one token to the parser; nothing runs).
  -- Without it, `x <- … [fmt|…|] …` failed classification and fell through
  -- to the expression path ("parse error on input `<-'") — found live in the
  -- kata sweep, 2026-07-02.
  , QuasiQuotes, MultilineStrings
  ]

-- | The @--classify@ CLI contract: one verdict per positional file, in argv
-- order. Declaration verdicts also carry the structured export items harvested
-- from the same GHC parse. A signature has binders but no export item; an
-- equation has an 'EValue'. That distinction lets the resident block runner
-- keep signatures with their equations while splitting true redefinitions.
--
-- > {"verdicts":[{"kind":"bind","binders":["x"],"items":[]},
-- >              {"kind":"decl","binders":["sq"],"items":[["EValue","sq"]]},
-- >              {"kind":"expr","binders":[],"items":[]}]}
renderVerdictsJson :: [StmtBinders] -> String
renderVerdictsJson sbs =
  "{\"verdicts\":[" ++ intercalate "," (map renderVerdict sbs) ++ "]}"
  where
    renderVerdict (StmtBinders kind binders items) =
      "{\"kind\":" ++ jsonString (turnKindWireName kind)
        ++ ",\"binders\":[" ++ intercalate "," (map jsonString binders) ++ "]"
        ++ ",\"items\":[" ++ intercalate "," (map renderExportItem items) ++ "]}"

    renderExportItem (EValue name) =
      "[\"EValue\"," ++ jsonString name ++ "]"
    renderExportItem (EPattern name) =
      "[\"EPattern\"," ++ jsonString name ++ "]"
    renderExportItem (EType name cons) =
      "[\"EType\"," ++ jsonString name ++ ",["
        ++ intercalate "," (map jsonString cons) ++ "]]"
    renderExportItem (EClass name methods) =
      "[\"EClass\"," ++ jsonString name ++ ",["
        ++ intercalate "," (map jsonString methods) ++ "]]"

--------------------------------------------------------------------------------
-- Turn-mode rich result (--turn) — a tagged variant over the verdict
--------------------------------------------------------------------------------

-- | One bound-value record from a BIND turn: the mint'd 'stableVarId', the
-- thin session iface module it was written under, its closure/data tier, and
-- its rendered type. Carried by the 'Bind' turn result.
data ValueTier
  = ForceData
  | RetainOpaque
  deriving (Eq, Show)

data BoundBinder = BoundBinder
  { bbName        :: String
  , bbVarId       :: Word64
  , bbModule      :: String
  , bbTier        :: ValueTier
  , bbTypeDisplay :: String
  , bbRootHead    :: Maybe TypeIdentity
  , bbHostAuthority :: Maybe HostBindingAuthority
  } deriving (Eq, Show)

-- | The rich result of a @--turn@ run. 'TDecl' never compiles — its
-- 'toDeclItems' come from a whole-module parse ('extractBindersNamed' over
-- the @--turn@ decl turn's own spliced scratch module), not this module's
-- statement parse, because a decl-batch caller (@--turn-verdict decl@ over N
-- declarations joined into one module) has no single statement to parse.
-- 'TBind'/'TExpr'
-- carry what the selected template variant actually compiled to. The
-- wire-visible tag (the CBOR encoder) is @"Decl"@\/@"Bind"@\/@"Expr"@
-- regardless of these constructor names.
--
-- 'TDecl's @toBinders@ is UNRELIABLE as a verbatim echo of the supplied
-- verdict: a decl-batch verdict (@--turn-verdict decl@, no @:name,name…@
-- suffix) carries an empty binder list, so 'runTurnMode' DERIVES
-- @toBinders@ from 'toDeclItems'' head names ('exportItemName') whenever the
-- verdict itself supplies none. @toBinders@ is therefore never a bare echo
-- of the verdict on the decl path — a 'TurnOut' consumer should read it as
-- "the binders this turn introduces", not as "what the verdict said".
data TurnOut
  = TDecl
      { toBinders   :: [Text]
      , toDeclItems :: [ExportItem]
      , toDeclarationSource :: DeclarationSource
      }
  | TBind
      { toBinders       :: [Text]
      , toVariant       :: Int
      , toBoundBinders  :: [BoundBinder]
      , toAsks          :: [YieldSite]
      , toWrappedSource :: Text
      }
  | TExpr
      { toVariant       :: Int
      , toAsks          :: [YieldSite]
      , toWrappedSource :: Text
      }
  deriving (Eq, Show)

-- | One typed suspension site as JSON. The historical @asks.json@ filename
-- now carries the general answer-plus-live-input contract; ordinary ask/fork
-- sites simply have an empty @inputs@ list.
renderAskJson :: YieldSite -> String
renderAskJson (YieldSite site origin ordinal answer inputs witnesses declaration signatures) =
  "{\"site\":" ++ show site
    ++ ",\"origin\":" ++ jsonString (T.unpack origin)
    ++ ",\"ordinal\":" ++ show ordinal
    ++ ",\"type\":" ++ jsonString (T.unpack (stType answer))
    ++ ",\"modules\":" ++ renderModules (stModules answer)
    ++ ",\"heads\":" ++ renderHeads (stHeads answer)
    ++ ",\"inputs\":[" ++ intercalate "," (map renderSiteType inputs) ++ "]"
    ++ ",\"input_type_witnesses\":[" ++ intercalate "," (map (maybe "null" (maybe "null" jsonString . renderCheckedTypeWitness)) witnesses) ++ "]"
    ++ ",\"reply_declaration\":" ++ maybe "null" (jsonString . T.unpack) declaration
    ++ ",\"request_type_signatures\":" ++ maybe "null" (jsonString . renderRequestTypeSignatures) signatures ++ "}"
  where
    renderSiteType (SiteType ty modules heads) =
      "{\"type\":" ++ jsonString (T.unpack ty)
        ++ ",\"modules\":" ++ renderModules modules
        ++ ",\"heads\":" ++ renderHeads heads ++ "}"
    renderModules modules =
      "[" ++ intercalate "," (map (jsonString . T.unpack) modules) ++ "]"
    renderHeads heads =
      "[" ++ intercalate "," (map renderHead heads) ++ "]"
    renderHead (NominalHead unit modul name) =
      "{\"unit\":" ++ jsonString (T.unpack unit)
        ++ ",\"module\":" ++ jsonString (T.unpack modul)
        ++ ",\"name\":" ++ jsonString (T.unpack name) ++ "}"
