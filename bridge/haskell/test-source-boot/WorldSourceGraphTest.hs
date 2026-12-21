module WorldSourceGraphTest (worldCapturedSourceGraph, worldDriverGrowth, worldExternalOptions) where

import Control.Exception (tryJust)
import Control.Monad (forM_, unless, void)
import Control.Monad.IO.Class (liftIO)
import qualified Data.ByteString as BS
import qualified Data.ByteString.Char8 as BSC
import qualified Data.Map.Strict as Map
import GHC (GhcLink(NoLink), LoadHowMuch(LoadAllTargets), SuccessFlag(..), getSession
  , getSessionDynFlags, guessTarget, noBackend, runGhc, setSession, setSessionDynFlags, setTargets)
import GHC.Driver.Env (hscSetFlags, hsc_dflags, hsc_home_unit, hsc_mod_graph)
import GHC.Driver.Make (load')
import GHC.Driver.Session (DynFlags(..))
import GHC.Types.Error (mkUnknownDiagnostic)
import GHC.Types.PkgQual (PkgQual(..))
import GHC.Unit.Finder (FindResult(..), findImportedModule)
import GHC.Unit.Home (homeUnitAsUnit, homeUnitId)
import GHC.Unit.Module (mkModuleName, moduleNameString, moduleUnit)
import GHC.Unit.Module.Graph (ModuleGraphNode(..), emptyMG, mgModSummaries', mkModuleGraph, mkNodeKey)
import GHC.Unit.Module.Location (ml_hs_file)
import GHC.Unit.Module.ModSummary (ModSummary(..), ms_mod_name)
import GHC.Unit.Types (IsBootInterface(..))
import GHC.Utils.Fingerprint (fingerprintByteString)
import SourceBootFixtureSupport (withScratch)
import System.Directory (createDirectory, removeFile)
import System.IO.Error (isUserError)
import System.FilePath ((</>))
import Tidepool.ExactHydration (depanalSourceModules)
import Tidepool.ExtractUtil (getLibdir)
import Tidepool.WorldSourceGraph

-- Let GHC choose the real source graph, then take the source files away and
-- place a false package shadow and an unrelated module in the receiving tree.
worldCapturedSourceGraph :: IO ()
worldCapturedSourceGraph = withScratch $ \root -> do
  let files = Map.fromList
        [ ("A.hs","{-# LANGUAGE PackageImports #-}\n{-# OPTIONS_GHC -Wno-orphans #-}\nmodule A where\nimport {-# SOURCE #-} B\nimport qualified Data.Maybe as Local\nimport qualified \"base\" Data.Maybe as Package\nimport qualified Data.List\nx = Package.isJust (Just Local.value)\n")
        , ("B.hs","module B where\ndata T = T\n")
        , ("B.hs-boot","module B where\ndata T\n")
        , ("Data/Maybe.hs","module Data.Maybe where\nvalue = True\n")
        ]
      path name = map (\c -> if c == '.' then '/' else c) (moduleNameString name) ++ ".hs"
      resolve name boot = pure $ do
        let relative = path name ++ if boot == IsBoot then "-boot" else ""
        bytes <- Map.lookup relative files
        pure (root </> relative,bytes,fingerprintByteString bytes)
      graphFacts graph = [(mkNodeKey node,edges,ms_hs_hash summary,ml_hs_file (ms_location summary))
        | node@(ModuleNode edges summary) <- mgModSummaries' graph]
      rootName = mkModuleName "A"
  createDirectory (root </> "Data")
  forM_ (Map.toList files) $ \(file,bytes) -> BS.writeFile (root </> file) bytes
  headers <- newWorldSourceHeaders
  let inputs = WorldSourceGraph resolve (\name -> [root </> path name])
        (\_ _ _ -> pure ()) (Just headers) "world.cell.source_headers_"
  libdir <- getLibdir
  runGhc (Just libdir) $ do
    flags <- getSessionDynFlags
    void (setSessionDynFlags flags {importPaths=[root],backend=noBackend,ghcLink=NoLink})
    target <- guessTarget (root </> "A.hs") Nothing Nothing
    setTargets [target]
    physical <- depanalSourceModules []
    liftIO $ do
      unless (length (graphFacts physical) == 4) (fail "physical oracle missed HOME or boot")
      forM_ (Map.keys files) (removeFile . (root </>))
      writeFile (root </> "Data/List.hs") "module Data.List where\n"
      writeFile (root </> "Absent.hs") "module Absent where\n"
    cold <- loadWorldSourceGraph inputs [] [rootName] emptyMG
    warm <- loadWorldSourceGraph inputs [] [rootName] emptyMG
    env <- getSession
    liftIO $ do
      unless (graphFacts cold == graphFacts physical && graphFacts warm == graphFacts physical)
        (fail "captured graph differs from GHC's physical source selection")
      count <- worldHeaderCount headers
      unless (count == 4 && null (importPaths (hsc_dflags env))) (fail "open or incomplete World source graph")
      let selected name = case [summary | ModuleNode _ summary <- mgModSummaries' warm
                            , ms_mod_name summary == name] of
            [summary] -> pure summary
            _ -> fail "expected one ordinary captured summary"
      importer <- selected rootName
      detachedImporter <- detachWorldSummary headers importer
      case detachedImporter of
        Nothing | ms_hspp_file importer == "main/A.hs" -> pure ()
        _ -> fail "captured SOURCE importer lost its parser coordinate or became reusable"
      leaf <- selected (mkModuleName "Data.Maybe")
      detached <- detachWorldSummary headers leaf >>= maybe (fail "captured leaf refused") pure
      let directory = Just (root </> "another-operation")
          flags = (hsc_dflags env) {hiDir=directory,objectDir=directory,stubDir=directory}
          rebound = bindWorldSummary (hscSetFlags flags env) detached
          effective = ms_hspp_opts rebound
      unless (ms_hspp_file rebound == "main/Data/Maybe.hs" && ms_hs_hash rebound == ms_hs_hash leaf
          && all (== directory) [hiDir effective,objectDir effective,stubDir effective])
        (fail "retained leaf lost its source or aliased the previous output directory")
      let home = hsc_home_unit env
      shadow <- findImportedModule env (mkModuleName "Data.Maybe") NoPkgQual
      package <- findImportedModule env (mkModuleName "Data.List") NoPkgQual
      missing <- findImportedModule env (mkModuleName "Absent") (ThisPkg (homeUnitId home))
      case (shadow,package,missing) of
        (Found _ chosen,Found _ external,NotFound {fr_paths=paths})
          | moduleUnit chosen == homeUnitAsUnit home, moduleUnit external /= homeUnitAsUnit home
          , paths == [root </> "Absent.hs"] -> pure ()
        _ -> fail "closed Finder admitted a scratch module or lost package shadowing"
    result <- load' Nothing LoadAllTargets mkUnknownDiagnostic Nothing warm
    case result of
      Succeeded -> pure ()
      Failed -> liftIO (fail "GHC could not load source buffers after scratch replacement")

-- FileArgs accepts @files even in a source pragma. The installed flags
-- would then depend on bytes outside the committed World source domain.
worldExternalOptions :: IO ()
worldExternalOptions = withScratch $ \root -> do
  let owner = mkModuleName "OutsideOptions"
      path = root </> "OutsideOptions.hs"
      options = root </> "extra-options"
      bytes = BSC.pack ("{-# OPTIONS_GHC @" ++ options ++ " #-}\nmodule OutsideOptions where\n")
      resolve name NotBoot | name == owner = pure (Just (path,bytes,fingerprintByteString bytes))
      resolve _ _ = pure Nothing
  writeFile options "-Wno-orphans\n"
  headers <- newWorldSourceHeaders
  let inputs = WorldSourceGraph resolve (const [path]) (\_ _ _ -> pure ()) (Just headers)
        "world.cell.source_headers_"
  libdir <- getLibdir
  result <- tryJust (\failure -> if isUserError failure then Just () else Nothing) $
    runGhc (Just libdir) $ do
      flags <- getSessionDynFlags
      void (setSessionDynFlags flags {backend=noBackend,ghcLink=NoLink})
      void (loadWorldSourceGraph inputs [] [owner] emptyMG)
  count <- worldHeaderCount headers
  unless (result == Left () && count == 0)
    (fail "captured header accepted options from an external response file")

-- The warm proposal reaches every old HOME node in both cases. Only checking
-- additional imports against the closed namespace can distinguish the second.
worldDriverGrowth :: IO ()
worldDriverGrowth = withScratch $ \root -> do
  let x = mkModuleName "X"
      y = mkModuleName "Y"
      label name = root </> moduleNameString name ++ ".hs"
      resolve _ IsBoot = pure Nothing
      resolve name NotBoot = pure $ do
        bytes <- lookup name [(x,"module X where\n"),(y,"module Y where\n")]
        pure (label name,bytes,fingerprintByteString bytes)
      inputs = WorldSourceGraph resolve (\name -> [label name])
        (\_ _ _ -> pure ()) Nothing "world.cell.source_headers_"
  libdir <- getLibdir
  runGhc (Just libdir) $ do
    flags <- getSessionDynFlags
    void (setSessionDynFlags flags {importPaths=[root],backend=noBackend,ghcLink=NoLink})
    support <- loadWorldSourceGraph inputs [] [x] emptyMG
    let tryDriver name extra = do
          let path = label (mkModuleName name)
          liftIO (writeFile path ("module " ++ name ++ " where\nimport X\n" ++ extra))
          fresh <- getSession >>= liftIO . clearWorldSearch
          setSession fresh {hsc_mod_graph=emptyMG}
          target <- guessTarget path Nothing Nothing
          setTargets [target]
          driver <- depanalSourceModules []
          joined <- case (mgModSummaries' driver,mgModSummaries' support) of
            ([ModuleNode [] summary],[node]) ->
              pure (mkModuleGraph [ModuleNode [mkNodeKey node] summary,node])
            _ -> liftIO (fail "driver fixture did not isolate a singleton root and its offered dependency")
          accepted <- installWorldDriverGraph inputs [] driver joined
          pure (driver,accepted)
    (_,first) <- tryDriver "D" ""
    installed <- getSession
    generated <- liftIO (findImportedModule installed (mkModuleName "D") NoPkgQual)
    case generated of
      Found location _ | first && ml_hs_file location == Just (root </> "D.hs") -> pure ()
      _ -> liftIO (fail "a complete join lost its generated driver")
    (changed,second) <- tryDriver "E" "import Y\n"
    restored <- loadWorldSourceGraph inputs [] [] changed
    let names = [ms_mod_name summary | ModuleNode _ summary <- mgModSummaries' restored]
    unless (not second && x `elem` names && y `elem` names)
      (liftIO (fail "partial driver join dropped its new HOME import"))
