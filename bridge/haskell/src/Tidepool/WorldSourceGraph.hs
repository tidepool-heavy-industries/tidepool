-- | Source-only HOME lookup for a captured World. The path in a ModLocation is
-- a receiving label. No captured support module goes through GHC's downsweep,
-- which hashes even cached summaries and probes the filesystem for boot files.
module Tidepool.WorldSourceGraph
  ( WorldSourceGraph(..), WorldSourceHeaders, newWorldSourceHeaders, worldHeaderCount
  , cleanWorldSourceSummary, homeSourceCoordinate
  , clearWorldSearch, installWorldFinder, loadWorldSourceGraph
  , WorldSummary, detachWorldSummary, bindWorldSummary, adoptWorldHeaders
  , residentDriverGraph, installWorldDriverGraph
  ) where

import Control.Monad (forM, forM_, unless, when)
import Control.Monad.IO.Class (liftIO)
import qualified Data.ByteString as BS
import Data.IORef (IORef, atomicModifyIORef', newIORef, readIORef)
import qualified Data.Map.Strict as Map
import qualified Data.Set as Set
import Data.Word (Word64)
import GHC (Ghc, getSession, setSession)
import GHC.Data.OsPath (unsafeEncodeUtf)
import GHC.Data.StringBuffer (StringBuffer, stringBufferFromByteString)
import GHC.Driver.Config.Diagnostic (initDiagOpts, initPrintConfig)
import GHC.Driver.Config.Finder (initFinderOpts)
import GHC.Driver.Config.Parser (initParserOpts)
import GHC.Driver.Env (HscEnv(..), hscSetFlags, hsc_home_unit, hsc_all_home_unit_ids)
import GHC.Driver.Errors (mkDriverPsHeaderMessage, printOrThrowDiagnostics)
import GHC.Driver.Errors.Types (DriverMessage(..), GhcMessage(..), checkBuildingCabalPackage)
import GHC.Driver.Session
  ( DynFlags(..), GeneralFlag(..), GhcMode(..), gopt, gopt_unset
  , parseDynamicFilePragma, WarningFlag(Opt_WarnMisplacedPragmas), wopt, xopt )
import GHC.Fingerprint.Type (Fingerprint)
import GHC.Utils.Fingerprint (fingerprintByteString)
import qualified GHC.LanguageExtensions.Type as LangExt
import GHC.Parser.Header (checkProcessArgsResult, getImports, getOptions)
import GHC.Parser.Lexer (pExtsBitmap)
import GHC.Rename.Names (renameRawPkgQual)
import GHC.Types.Error (Messages, getMessages, isEmptyMessages, mkMessages)
import GHC.Types.PkgQual (PkgQual(..), RawPkgQual)
import GHC.Types.SourceError (throwErrors, throwOneError)
import GHC.Types.SourceFile (HscSource(..))
import GHC.Types.SrcLoc (Located, getLoc, noSrcSpan, unLoc)
import GHC.Unit.Finder (addHomeModuleToFinder, initFinderCache, mkHomeModLocation)
import GHC.Unit.Finder.Types (FinderCache(..), InstalledFindResult(..))
import GHC.Unit.Home (homeUnitAsUnit, homeUnitId, homeUnitInstantiations, isHomeUnitDefinite)
import GHC.Unit.Module (Module, ModuleName, mkModule, moduleName, moduleNameString, moduleUnit)
import GHC.Unit.Module.Graph (ModuleGraph, ModuleGraphNode(..), mgModSummaries', mkModuleGraph, mkNodeKey)
import GHC.Unit.Module.Location (ModLocation, ml_hs_file, addBootSuffixLocn, removeBootSuffix)
import GHC.Unit.Module.ModSummary (ModSummary(..), isBootSummary, msDeps, ms_mod_name)
import GHC.Unit.Types (GenWithIsBoot(..), IsBootInterface(..), unitString)
import GHC.Utils.Error (mkPlainErrorMsgEnvelope)
import System.FilePath ((</>), dropExtension, pathSeparator, takeExtension)
import Tidepool.Timing (emitCount, readTimingEnabled)

data WorldSourceGraph = WorldSourceGraph
  { resolveWorldSource :: ModuleName -> IsBootInterface -> IO (Maybe (FilePath, BS.ByteString, Fingerprint))
  , worldSourceCandidates :: ModuleName -> [FilePath]
  , checkWorldSourceFlags :: FilePath -> DynFlags -> DynFlags -> IO ()
  , worldSourceHeaders :: Maybe WorldSourceHeaders
  , worldHeaderPrefix :: String
  }

-- Keep only raw syntax from warning-free headers. Re-apply FileArgs under
-- the receiving flags and resolve raw package names in its own unit state.
type RawImports = [(RawPkgQual, Located ModuleName)]
data ParserPolicy = ParserPolicy !Word64 !Bool deriving Eq
data Header = Header
  { headerOwner :: !Module
  , headerFingerprint :: !Fingerprint
  , headerBytes :: !BS.ByteString
  , headerOptionPolicy :: !ParserPolicy
  , headerOptions :: ![Located String]
  , headerImportPolicy :: !ParserPolicy
  , headerImports :: !(RawImports,RawImports,Bool)
  }

-- getOptions discards ignored misplaced pragmas. A receiving session that
-- enables this warning must scan again and perform its own fatality check.
optionPolicy :: DynFlags -> ParserPolicy
optionPolicy flags = ParserPolicy (pExtsBitmap (initParserOpts flags)) (wopt Opt_WarnMisplacedPragmas flags)

importPolicy :: DynFlags -> ParserPolicy
importPolicy flags = ParserPolicy (pExtsBitmap (initParserOpts flags)) (xopt LangExt.ImplicitPrelude flags)

newtype WorldSourceHeaders = WorldSourceHeaders (IORef (Map.Map FilePath Header))

newWorldSourceHeaders :: IO WorldSourceHeaders
newWorldSourceHeaders = WorldSourceHeaders <$> newIORef Map.empty

worldHeaderCount :: WorldSourceHeaders -> IO Int
worldHeaderCount (WorldSourceHeaders headers) = Map.size <$> readIORef headers

-- A driver can borrow a qualification summary only if this load completed
-- FileArgs without diagnostics. The table is owned by this immutable source
-- generation. A warning-bearing load evicts any older syntax for the path.
cleanWorldSourceSummary :: WorldSourceHeaders -> ModSummary -> IO Bool
cleanWorldSourceSummary (WorldSourceHeaders headers) summary = do
  table <- readIORef headers
  let flags = ms_hspp_opts summary
  pure $ case ml_hs_file (ms_location summary) >>= (`Map.lookup` table) of
    Just header -> ms_mod summary == headerOwner header
      && ms_hs_hash summary == headerFingerprint header && importPolicy flags == headerImportPolicy header
    Nothing -> False

-- A driver-only depanal must have no captured entries even in its Finder.
-- hscSetFlags also sets the home-unit flags restored by hscSetActiveUnitId.
clearWorldSearch :: HscEnv -> IO HscEnv
clearWorldSearch env = do
  let home = hsc_home_unit env
      original = hsc_FC env
      flags = gopt_unset ((hsc_dflags env) {importPaths=[],workingDirectory=Nothing}) Opt_DiagnosticsShowCaret
  unless (ghcMode flags == CompManager && isHomeUnitDefinite home
      && hsc_all_home_unit_ids env == Set.singleton (homeUnitId home))
    (fail "captured source graph requires one definite HOME unit in CompManager")
  local <- initFinderCache
  let cache (GWIB owner _) | moduleUnit owner == homeUnitId home = local
                           | otherwise = original
      finder = local
        { lookupFinderCache = \key -> lookupFinderCache (cache key) key
        , addToFinderCache = \key -> addToFinderCache (cache key) key
        , lookupFileCache = \_ -> fail "captured source has an external file usage"
        }
  pure (hscSetFlags flags env) {hsc_FC=finder}

-- GHC's normal package search still decides unqualified fallback, explicit
-- package imports and hidden packages. HOME misses include every ordered
-- candidate for diagnostics. Explicitly registered lexical views take priority.
installWorldFinder :: WorldSourceGraph -> HscEnv -> IO HscEnv
installWorldFinder inputs env = do
  closed <- clearWorldSearch env
  let base = hsc_FC closed
      home = homeUnitId (hsc_home_unit closed)
      lookupHome key@(GWIB owner boot) = do
        cached <- lookupFinderCache base key
        case cached of
          Nothing | moduleUnit owner == home -> do
            let name = moduleName owner
            source <- resolveWorldSource inputs name boot
            let found = case source of
                  Just (path,_,_) -> InstalledFound (locationFor closed name boot path) owner
                  Nothing -> InstalledNotFound (map unsafeEncodeUtf (worldSourceCandidates inputs name)) (Just home)
            addToFinderCache base key found
            pure (Just found)
          _ -> pure cached
  pure closed {hsc_FC=base {lookupFinderCache=lookupHome}}

locationFor :: HscEnv -> ModuleName -> IsBootInterface -> FilePath -> ModLocation
locationFor env name boot path =
  let regular = mkHomeModLocation (initFinderOpts (hsc_dflags env)) name
      encoded = unsafeEncodeUtf path
  in case boot of
       IsBoot -> addBootSuffixLocn (regular (removeBootSuffix encoded))
       NotBoot -> regular encoded

-- GHC embeds these parser coordinates into generated error literals. Use
-- exactly the same spelling for ordinary, generated and captured sources.
homeSourceCoordinate :: Module -> FilePath -> FilePath
homeSourceCoordinate owner path = unitString (moduleUnit owner) </>
  map (\c -> if c == '.' then pathSeparator else c) (moduleNameString (moduleName owner))
    ++ takeExtension path

-- A clean FileArgs result belongs to the fixed worker and captured source
-- generation. Keep resolved imports without the issuing session, its Finder,
-- a parsed module or any of the three per-operation output paths.
data WorldSummary = WorldSummary !FilePath !Header !DynFlags
  ![(PkgQual, Located ModuleName)] !Bool

detachWorldSummary :: WorldSourceHeaders -> ModSummary -> IO (Maybe WorldSummary)
detachWorldSummary headers@(WorldSourceHeaders table) summary = do
  clean <- cleanWorldSourceSummary headers summary
  current <- readIORef table
  pure $ if clean then detach current else Nothing
  where
    detach current = do
      path <- ml_hs_file (ms_location summary)
      header <- Map.lookup path current
      let flags = (ms_hspp_opts summary) {hiDir=Nothing, objectDir=Nothing, stubDir=Nothing}
          imports = ms_textual_imps summary
          evaluated = foldr (\(qualifier,name) rest -> qualifier `seq` name `seq` rest) () imports
      if ms_hsc_src summary == HsSrcFile && null (ms_srcimps summary)
          && null (importPaths flags) && workingDirectory flags == Nothing
        then evaluated `seq` pure $! WorldSummary path header
          flags imports (ms_ghc_prim_import summary)
        else Nothing

bindWorldSummary :: HscEnv -> WorldSummary -> ModSummary
bindWorldSummary env (WorldSummary path header flags imports prim) =
  capturedSummary env (headerOwner header) NotBoot path (headerFingerprint header)
    (headerBytes header) effective [] imports prim
  where
    current = hsc_dflags env
    effective = flags {hiDir=hiDir current, objectDir=objectDir current, stubDir=stubDir current}

-- Only detached, warning-free headers can cross materializations. A receiving
-- source domain has the same logical labels, but owns its own mutable table.
-- Check the parser policy before making any row available to the driver.
adoptWorldHeaders :: WorldSourceHeaders -> DynFlags -> [WorldSummary] -> IO Bool
adoptWorldHeaders (WorldSourceHeaders table) flags summaries
  | all compatible summaries = do
      let admitted = Map.fromList [(path,header) | WorldSummary path header _ _ _ <- summaries]
      atomicModifyIORef' table (\current -> (Map.union admitted current,()))
      pure True
  | otherwise = pure False
  where
    compatible (WorldSummary _ header _ _ _) = headerOptionPolicy header == optionPolicy flags

-- The fingerprint covers the complete original bytes, including any BOM.
sourceBuffer :: BS.ByteString -> StringBuffer
sourceBuffer bytes = stringBufferFromByteString $
  if BS.pack [0xef,0xbb,0xbf] `BS.isPrefixOf` bytes then BS.drop 3 bytes else bytes

capturedSummary :: HscEnv -> Module -> IsBootInterface -> FilePath -> Fingerprint -> BS.ByteString
  -> DynFlags -> [(PkgQual,Located ModuleName)] -> [(PkgQual,Located ModuleName)] -> Bool -> ModSummary
capturedSummary env owner boot path fingerprint bytes effective sources imports prim = ModSummary
  { ms_mod=owner,ms_hsc_src=if boot == IsBoot then HsBootFile else HsSrcFile
  , ms_location=locationFor env (moduleName owner) boot path,ms_hs_hash=fingerprint
  , ms_obj_date=Nothing,ms_dyn_obj_date=Nothing,ms_iface_date=Nothing,ms_hie_date=Nothing
  , ms_srcimps=sources,ms_textual_imps=imports,ms_ghc_prim_import=prim,ms_parsed_mod=Nothing
  , ms_hspp_file=homeSourceCoordinate owner path,ms_hspp_opts=effective,ms_hspp_buf=Just (sourceBuffer bytes) }

-- A generated leaf and its captured support have the same FileArgs
-- boundary. GHC expands @files against the process CWD, outside the sealed
-- sources. Neither preprocessing nor diagnostics may reopen those paths.
worldFileArgs :: WorldSourceGraph -> FilePath -> DynFlags -> [Located String]
  -> IO (DynFlags,Messages DriverMessage)
worldFileArgs inputs path flags options = do
  checkWorldSourceFlags inputs path flags flags
  when (any (responseFile . unLoc) options) (fail "captured source requires an external options file")
  (effective,unhandled,warnings) <- parseDynamicFilePragma flags options
  checkProcessArgsResult unhandled
  checkWorldSourceFlags inputs path flags effective
  when (takeExtension path `notElem` [".hs",".hs-boot",".hsig"]
      || xopt LangExt.Cpp effective || gopt Opt_Pp effective)
    (fail "captured source requires an unsupported preprocessor")
  pure (gopt_unset effective Opt_DiagnosticsShowCaret,warnings)
  where
    responseFile ('@':_) = True
    responseFile _ = False

-- A resident expression owns immutable generated bytes and no object or
-- interface file. GHC Make's normal buffer path writes those bytes to a
-- temporary file, preprocesses and rereads it. Build the same ordinary leaf
-- directly. FileArgs diagnostics still use the ordinary preprocessing hook
-- to preserve warnings, fatality and the original physical coordinates.
residentDriverGraph :: WorldSourceGraph -> HscEnv -> FilePath -> BS.ByteString -> IO (Maybe ModuleGraph)
residentDriverGraph inputs env path bytes
  | takeExtension path /= ".hs" || not (null (importPaths flags))
      || workingDirectory flags /= Nothing = pure Nothing
  | otherwise = do
      let (messages,options) = getOptions (initParserOpts flags) buffer path
      (effective,warnings) <- worldFileArgs inputs path flags options
      if not (isEmptyMessages messages && isEmptyMessages warnings) then pure Nothing else do
        parsed <- getImports (initParserOpts effective) (xopt LangExt.ImplicitPrelude effective)
          buffer path path
        pure $ case parsed of
          Right ([],ordinary,prim,located) ->
            let owner = mkModule (homeUnitAsUnit (hsc_home_unit env)) (unLoc located)
                resolve (qualifier,name) = (renameRawPkgQual (hsc_unit_env env) (unLoc name) qualifier,name)
                summary = capturedSummary env owner NotBoot path (fingerprintByteString bytes)
                  bytes effective [] (map resolve ordinary) prim
            in Just (mkModuleGraph [ModuleNode [] summary])
          _ -> Nothing
  where
    buffer = sourceBuffer bytes
    flags = (hsc_dflags env) {dumpPrefix=dropExtension path ++ "."}

summaryFor :: WorldSourceGraph -> HscEnv -> ModuleName -> IsBootInterface
  -> (FilePath, BS.ByteString, Fingerprint) -> IO ModSummary
summaryFor inputs env name boot (path,bytes,fingerprint) = do
  let home = hsc_home_unit env
      owner = mkModule (homeUnitAsUnit home) name
      flags = (hsc_dflags env) {dumpPrefix=dropExtension path ++ "."}
      parser = initParserOpts flags
      logical = homeSourceCoordinate owner path
      buffer = sourceBuffer bytes
      valid header = owner == headerOwner header && fingerprint == headerFingerprint header
        && bytes == headerBytes header && optionPolicy flags == headerOptionPolicy header
      lookupHeader (WorldSourceHeaders table) = Map.lookup path <$> readIORef table
  unless (null (importPaths flags) && workingDirectory flags == Nothing)
    (fail "captured source summary has an open HOME search path")
  prior <- maybe (pure Nothing) lookupHeader (worldSourceHeaders inputs)
  let seed = prior >>= \header -> if valid header then Just header else Nothing
  let (parserMessages,options) = case seed of
        Just header -> (mempty,headerOptions header)
        Nothing -> getOptions parser buffer logical
  (effective,flagMessages) <- worldFileArgs inputs path flags options
  let clean = isEmptyMessages parserMessages && isEmptyMessages flagMessages
      parserOptions = initParserOpts effective
      prelude = xopt LangExt.ImplicitPrelude effective
      reuse = case seed of
        Just header | clean && importPolicy effective == headerImportPolicy header ->
          Just (headerImports header)
        _ -> Nothing
  unless clean $ forM_ (worldSourceHeaders inputs) $ \(WorldSourceHeaders table) ->
    atomicModifyIORef' table (\current -> (Map.delete path current,()))
  let printMessages = printOrThrowDiagnostics (hsc_logger env)
        (initPrintConfig effective) (initDiagOpts effective)
  printMessages (GhcPsMessage <$> parserMessages)
  printMessages (GhcDriverMessage <$> flagMessages)
  (sourceImports,ordinaryImports,prim,event) <- case reuse of
    Just (sources,ordinary,prim) -> pure (sources,ordinary,prim,"reused")
    Nothing -> do
      (sources,ordinary,prim,parsed) <- getImports parserOptions prelude buffer logical logical
        >>= either (throwErrors . fmap GhcDriverMessage . mkMessages
              . fmap mkDriverPsHeaderMessage . getMessages) pure
      unless (unLoc parsed == name) $ throwOneError (mkPlainErrorMsgEnvelope
        (getLoc parsed) (GhcDriverMessage (DriverFileModuleNameMismatch (unLoc parsed) name)))
      when (takeExtension path == ".hsig") $ throwOneError (mkPlainErrorMsgEnvelope
        (getLoc parsed) (GhcDriverMessage (DriverUnexpectedSignature name
          (checkBuildingCabalPackage effective) (homeUnitInstantiations home))))
      when clean $ forM_ (worldSourceHeaders inputs) $ \(WorldSourceHeaders table) ->
        atomicModifyIORef' table (\current -> (Map.insert path (Header owner fingerprint bytes (optionPolicy flags)
          options (importPolicy effective) (sources,ordinary,prim)) current,()))
      pure (sources,ordinary,prim,"parsed")
  timing <- readTimingEnabled
  emitCount timing (worldHeaderPrefix inputs ++ event ++ "." ++ unitString (moduleUnit owner)
    ++ ":" ++ moduleNameString name) 1
  let resolve (qualifier,located) =
        (renameRawPkgQual (hsc_unit_env env) (unLoc located) qualifier,located)
  pure (capturedSummary env owner boot path fingerprint bytes effective
    (map resolve sourceImports) (map resolve ordinaryImports) prim)

homeDependencies :: HscEnv -> Set.Set ModuleName -> ModSummary -> [(ModuleName,IsBootInterface)]
homeDependencies env excluded summary =
  [(unLoc name,boot) | (qualifier,GWIB name boot) <- msDeps summary
    , local qualifier, unLoc name `Set.notMember` excluded]
  where
    local NoPkgQual = True
    local (ThisPkg unit) = unit == homeUnitId (hsc_home_unit env)
    local (OtherPkg _) = False

registerSource :: HscEnv -> ModSummary -> IO ()
registerSource env summary = do
  registered <- addHomeModuleToFinder (hsc_FC env) (hsc_home_unit env)
    (GWIB (ms_mod_name summary) (isBootSummary summary)) (ms_location summary)
  unless (registered == ms_mod summary) (fail "captured source belongs to another HOME unit")

-- A driver can reach the entire offered closure and also import a new HOME
-- source. A driver-only sweep cannot see that extra edge. Verify every direct
-- selection before installing the joined graph and its generated root.
installWorldDriverGraph :: WorldSourceGraph -> [ModuleName] -> ModuleGraph -> ModuleGraph -> Ghc Bool
installWorldDriverGraph inputs excluded driver joined = do
  env <- getSession
  let nodes = mgModSummaries' joined
      summaries = [summary | ModuleNode _ summary <- nodes]
      byName = Map.fromList [(ms_mod_name summary,summary) | summary <- summaries]
      sameSource summary path fingerprint =
        ml_hs_file (ms_location summary) == Just path && ms_hs_hash summary == fingerprint
      matches (name,boot) = do
        fresh <- resolveWorldSource inputs name boot
        pure $ case (fresh,Map.lookup name byName) of
          (Just (path,_,fingerprint),Just selected) ->
            boot == NotBoot && sameSource selected path fingerprint
          (Nothing,Nothing) -> True
          _ -> False
  case mgModSummaries' driver of
    [ModuleNode [] target]
      | Map.size byName == length nodes
      , all (\summary -> ms_hsc_src summary == HsSrcFile
          && null (importPaths (ms_hspp_opts summary))) summaries
      , Just root <- Map.lookup (ms_mod_name target) byName
      , Just path <- ml_hs_file (ms_location target)
      , ms_mod root == ms_mod target && sameSource root path (ms_hs_hash target)
      , null (ms_srcimps target) -> do
          complete <- liftIO $ and <$> mapM matches (homeDependencies env (Set.fromList excluded) target)
          when complete $ do
            closed <- liftIO (installWorldFinder inputs env)
            liftIO (mapM_ (registerSource closed) summaries)
            setSession closed {hsc_mod_graph=joined}
          pure complete
    _ -> pure False

-- | GHC has already swept the generated driver in isolation. Starting at its
-- actual imports (or explicit public/canonical roots), include just the reached
-- HOME sources. Like Driver.Make, pair a normal summary with an existing boot
-- sibling and discover the implementation of every reached SOURCE module.
loadWorldSourceGraph :: WorldSourceGraph -> [ModuleName] -> [ModuleName] -> ModuleGraph -> Ghc ModuleGraph
loadWorldSourceGraph inputs excluded roots driver = do
  env <- getSession >>= liftIO . installWorldFinder inputs
  graph <- liftIO $ do
    let key summary = (ms_mod_name summary,isBootSummary summary)
        dependencies = homeDependencies env (Set.fromList excluded)
        register = registerSource env
    generated <- forM (mgModSummaries' driver) $ \node -> case node of
      ModuleNode [] summary | isBootSummary summary == NotBoot
          , null (importPaths (ms_hspp_opts summary)) -> register summary >> pure summary
      _ -> fail "expected an isolated generated driver"
    let initial = Map.fromList [(key summary,summary) | summary <- generated]
        explicit = [(name,NotBoot) | name <- roots]
        walk _ reached [] = pure reached
        walk visited reached (next@(name,boot):rest)
          | next `Set.member` visited = walk visited reached rest
          | otherwise = do
              let seen = Set.insert next visited
              source <- resolveWorldSource inputs name boot
              case source of
                Nothing -> walk seen reached rest
                Just entry -> do
                  summary <- summaryFor inputs env name boot entry
                  register summary
                  let partner = (name,if boot == NotBoot then IsBoot else NotBoot)
                  walk seen (Map.insert next summary reached) (partner : dependencies summary ++ rest)
    reached <- walk (Map.keysSet initial) initial (explicit ++ concatMap dependencies generated)
    forM_ explicit $ \root@(name,_) -> unless (Map.member root reached) $
      throwOneError (mkPlainErrorMsgEnvelope noSrcSpan (GhcDriverMessage (DriverModuleNotFound name)))
    let nodeKey summary = mkNodeKey (ModuleNode [] summary)
        node summary = ModuleNode (map nodeKey
          [selected | dependency <- bootEdge ++ dependencies summary
            , Just selected <- [Map.lookup dependency reached]]) summary
          where bootEdge = [(ms_mod_name summary,IsBoot) | isBootSummary summary == NotBoot]
    pure (mkModuleGraph (Map.elems (Map.fromList
      [(nodeKey summary,node summary) | summary <- Map.elems reached])))
  setSession env {hsc_mod_graph=graph}
  pure graph
