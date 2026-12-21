{-# LANGUAGE TemplateHaskell #-}

-- | The held-world literal Bash expansion is authorized by the selected
-- compiler inputs, independently of the spelling used to import the quoter.
module Tidepool.BashQuote
  ( BashQuoteAuthority, resolveBashQuoteAuthority, bashQuoteName
  , bashQuoteNames, bashQuoteExpression
  , bashQuoteQuoterOwner, bashQuoteRequiredOwners, BashQuoteProducerObservation
  , observeFreshBashQuoteInterface, observeAdmittedBashQuoteInterface
  , bashQuoteProducerDependencies, capturePrefixBashQuoteSources
  ) where

import Control.Exception (evaluate)
import Control.Monad (forM, unless)
import qualified Data.ByteString as BS
import qualified Data.Map.Strict as Map
import Data.List.NonEmpty (NonEmpty(..))
import qualified Data.List.NonEmpty as NonEmpty
import qualified Data.Set as Set
import GHC.Fingerprint.Type (Fingerprint)
import GHC.Driver.Env (HscEnv, hsc_HUG, hscEPS, lookupIfaceByModule, lookupType)
import GHC.Hs
import GHC.Data.FastString (FastString)
import GHC.Types.Avail (availNames)
import GHC.Types.Id (idName)
import GHC.Types.Name (Name, nameModule_maybe, nameOccName)
import GHC.Types.Name.Occurrence (occNameString)
import GHC.Types.Name.Reader (RdrName(Exact))
import GHC.Types.Name.Set (NameSet, mkNameSet)
import GHC.Types.SourceText (SourceText(NoSourceText))
import GHC.Types.TyThing (TyThing(AnId))
import GHC.Unit.External (ExternalPackageState(eps_PIT))
import GHC.Unit.Module.ModIface (ModIface, mi_module, mi_exports, mi_src_hash, mi_hsc_src, mi_iface_hash, mi_final_exts)
import GHC.Unit.Module (Module, ModuleName, mkModuleName, moduleName, moduleNameString, moduleUnit)
import GHC.Types.SourceFile (HscSource(..))
import GHC.Unit.Types (unitString)
import GHC.Utils.Fingerprint (fingerprintByteString)
import Tidepool.ExactHydration (CapturedInterfaceInputs, ExactIfaceArtifact(..), RequestIfaceDecoder, readCapturedExactIfaceClosureWithCheckedValues, selectVerifiedExactInterfaceProducts, verifiedExactInterface, verifiedExactInterfaceBody, verifiedInterfaceProducts, sameExactInterfaceIdentity)
import Language.Haskell.TH.Syntax (addDependentFile, lift, loc_filename, location, runIO)
import System.FilePath (takeDirectory, (</>))
import Tidepool.ExactScope
  ( CanonicalInterfaceAdmission(..), canonicalInterfaceInput, canonicalOrigin, isSourceOriginal, admittedInterfaceSourceSha256, ShippedHomeModuleOrigin(..), CanonicalAdmissionKind(..)
  , CanonicalInterfaceProof, captureCanonicalMetadata, capturedCanonicalMetadataProof
  , canonicalProofInterfaceBody, relocateCanonicalInterfaceProof, ShippedSources, resolveShippedHomeModuleWithEvidence )
import Tidepool.ArtifactBytes (captureArtifactBytes, artifactSha256)

-- These files are declared native compiler inputs. Changing the implementation
-- changes the compiler's audit, rather than accepting a same-named replacement.
shippedBashSource :: BS.ByteString
shippedBashSource = BS.pack $(do
  here <- loc_filename <$> location
  let source = takeDirectory here </> ".." </> ".." </> "lib/Tidepool/QQ/Bash.hs"
  addDependentFile source
  lift . BS.unpack =<< runIO (BS.readFile source))

shippedCommandSource :: BS.ByteString
shippedCommandSource = BS.pack $(do
  here <- loc_filename <$> location
  let source = takeDirectory here </> ".." </> ".." </> "lib/Tidepool/Command/Types.hs"
  addDependentFile source
  lift . BS.unpack =<< runIO (BS.readFile source))

shippedTextSource :: BS.ByteString
shippedTextSource = BS.pack $(do
  here <- loc_filename <$> location
  let source = takeDirectory here </> ".." </> ".." </> "lib/Tidepool/Data/Text.hs"
  addDependentFile source
  lift . BS.unpack =<< runIO (BS.readFile source))

-- Retain the actual selected interface allocations along with their exported
-- Names. The constructor is private; an occurrence or reconstructed Name cannot
-- issue this expansion authority.
data BashQuoteAuthority = BashQuoteAuthority
  { bqaQuoterName :: !Name
  , bqaCommandName :: !Name
  , bqaTextPackName :: !Name
  , bqaRetainedInterfaces :: ![(ModIface,Maybe CanonicalInterfaceAdmission)]
  }

-- Both pruning and lowering consume this one audited replacement recipe.
bashQuoteRecipe :: NonEmpty (String,String,BS.ByteString)
bashQuoteRecipe =
  ("Tidepool.QQ.Bash", "bash", shippedBashSource) :|
  [("Tidepool.Command.Types", "bashCommand", shippedCommandSource)
  ,("Tidepool.Data.Text", "pack", shippedTextSource)]

-- Demand metadata only; this set cannot issue expansion authority.
bashQuoteQuoterOwner :: ModuleName
bashQuoteQuoterOwner = let (owner,_,_) = NonEmpty.head bashQuoteRecipe in mkModuleName owner

bashQuoteRequiredOwners :: Set.Set ModuleName
bashQuoteRequiredOwners = Set.fromList [mkModuleName owner | (owner,_,_) <- NonEmpty.tail bashQuoteRecipe]

-- Dependency metadata only. The pipeline supplies fresh source facts from its
-- actual acquisition; these raw GHC facts alone grant no expansion authority.
-- Borrowed interfaces retain their captured canonical admission.
data BashQuoteProducerObservation = BashQuoteProducerObservation
  ModIface (Maybe CanonicalInterfaceAdmission)

recipeInterface :: ModIface -> Bool
recipeInterface interface = case
    [(occurrence,source) | (owner,occurrence,source) <- NonEmpty.toList bashQuoteRecipe
      , owner == moduleNameString (moduleName (mi_module interface))] of
  [(occurrence,source)] -> mi_hsc_src interface == HsSrcFile
    && mi_src_hash interface == fingerprintByteString source
    && length [name | name <- concatMap availNames (mi_exports interface)
      , nameModule_maybe name == Just (mi_module interface)
      , occNameString (nameOccName name) == occurrence] == 1
  _ -> False

observeFreshBashQuoteInterface :: Module -> HscSource -> Fingerprint -> ModIface
  -> Maybe BashQuoteProducerObservation
observeFreshBashQuoteInterface owner kind source interface
  | owner == mi_module interface, kind == mi_hsc_src interface
  , source == mi_src_hash interface, recipeInterface interface =
      Just (BashQuoteProducerObservation interface Nothing)
  | otherwise = Nothing

observeAdmittedBashQuoteInterface :: RequestIfaceDecoder -> HscEnv
  -> Map.Map (String,String) CanonicalInterfaceAdmission -> CanonicalInterfaceAdmission -> ModIface
  -> IO (Maybe BashQuoteProducerObservation)
observeAdmittedBashQuoteInterface decoder environment admissions admission interface
  | not (recipeInterface interface) = pure Nothing
  | ModuleInterfaceAdmission proof <- admission
  , isSourceOriginal (canonicalOrigin proof) = do
      let (artifact,_,_) = canonicalInterfaceInput proof
          owner = mi_module interface
      unless ((exactUnit artifact,exactModule artifact)
          == (unitString (moduleUnit owner),moduleNameString (moduleName owner)))
        (fail "literal Bash producer interface has another admitted owner")
      unless (admittedInterfaceSourceSha256 admission `elem`
          [artifactSha256 (captureArtifactBytes source) | (name,_,source) <- NonEmpty.toList bashQuoteRecipe
            , name == moduleNameString (moduleName owner)])
        (fail "literal Bash producer lacks its shipped source proof")
      -- The capture reader validates a complete dependency closure. Follow
      -- only this selected proof's exact requirements, never the HPT inventory.
      closure <- either fail pure (proofClosure Map.empty [admission])
      let readInput wanted = case Map.lookup (exactUnit wanted,exactModule wanted) closure of
            Just selectedProof -> canonicalProofInterfaceBody selectedProof wanted
            Nothing -> fail "literal Bash producer capture leaves its selected proof closure"
      captured <- readCapturedExactIfaceClosureWithCheckedValues decoder readInput environment
        [selectedArtifact | selectedProof <- Map.elems closure
          , let (selectedArtifact,_,_) = canonicalInterfaceInput selectedProof] [] >>= either fail pure
      selected <- either fail pure (selectVerifiedExactInterfaceProducts captured [artifact])
      case selected of
        [original] | sameRecipeInterface (snd (verifiedExactInterface original)) interface ->
          pure (Just (BashQuoteProducerObservation interface (Just admission)))
        _ -> fail "literal Bash producer interface differs from its selected capture"
  | otherwise = pure Nothing
  where
    proofClosure selected [] = Right selected
    proofClosure selected (ModuleInterfaceAdmission proof:rest) = do
      let (artifact,_,_) = canonicalInterfaceInput proof
          key = (exactUnit artifact,exactModule artifact)
      if Map.member key selected then proofClosure selected rest else do
        dependencies <- forM (exactRequirements artifact) $ \required -> maybe
          (Left "literal Bash producer lacks its exact canonical TYPE requirement") Right
          (Map.lookup required admissions)
        proofClosure (Map.insert key proof selected) (dependencies ++ rest)
    proofClosure _ (LocalInterfaceAdmission _:_) =
      Left "literal Bash producer canonical closure contains a native declaration"

sameRecipeInterface :: ModIface -> ModIface -> Bool
sameRecipeInterface expected actual = mi_module expected == mi_module actual
  && mi_hsc_src expected == mi_hsc_src actual
  && mi_src_hash expected == mi_src_hash actual
  && mi_iface_hash (mi_final_exts expected) == mi_iface_hash (mi_final_exts actual)
  && Set.fromList (concatMap availNames (mi_exports expected))
      == Set.fromList (concatMap availNames (mi_exports actual))

-- A complete authenticated recipe contributes only its two replacement
-- dependencies. Other observations and same-named foreign units add no roots.
bashQuoteProducerDependencies :: Module -> [BashQuoteProducerObservation]
  -> Map.Map Module (Set.Set Module)
bashQuoteProducerDependencies home observations = case traverse selected bashQuoteRecipe of
  Just (quoter :| dependencies) -> Map.singleton quoter (Set.fromList dependencies)
  _ -> Map.empty
  where
    selected (owner,_,_) = case [mi_module interface
        | BashQuoteProducerObservation interface _ <- observations
        , moduleUnit (mi_module interface) == moduleUnit home
        , moduleNameString (moduleName (mi_module interface)) == owner] of
      [actual] -> Just actual
      _ -> Nothing

-- The declaration prefix retains its own TYPE aliases. Attach source evidence
-- only for the matching compiler-issued interface and its immutable bytes.
capturePrefixBashQuoteSources :: Map.Map (String,String) CanonicalInterfaceProof -> CapturedInterfaceInputs
  -> IO (Map.Map (String,String) CanonicalInterfaceAdmission)
capturePrefixBashQuoteSources certified inputs = fmap Map.fromList $ forM matching $ \(key,selected,artifact,proof) -> do
  metadata <- capturedCanonicalMetadataProof <$> captureCanonicalMetadata Nothing proof
  let (original,packages,packageSha) = canonicalInterfaceInput metadata
  issued <- canonicalProofInterfaceBody metadata original
  unless (issued == verifiedExactInterfaceBody selected)
    (fail "literal Bash completed source differs from its retained interface bytes")
  relocated <- either fail pure (relocateCanonicalInterfaceProof metadata (artifact,packages,packageSha) Nothing)
  pure (key,ModuleInterfaceAdmission relocated)
  where
    recipeOwners = Set.insert bashQuoteQuoterOwner bashQuoteRequiredOwners
    matching = [(key,selected,artifact,proof)
      | selected <- verifiedInterfaceProducts inputs, let (artifact,_) = verifiedExactInterface selected
      , mkModuleName (exactModule artifact) `Set.member` recipeOwners
      , let key = (exactUnit artifact,exactModule artifact), Just proof <- [Map.lookup key certified]
      , isSourceOriginal (canonicalOrigin proof)
      , let (original,_,_) = canonicalInterfaceInput proof
      , sameExactInterfaceIdentity original artifact]

bashQuoteName :: BashQuoteAuthority -> Name
bashQuoteName authority = bqaRetainedInterfaces authority `seq` bqaQuoterName authority

bashQuoteNames :: BashQuoteAuthority -> NameSet
bashQuoteNames authority = mkNameSet [bqaQuoterName authority,bqaCommandName authority,bqaTextPackName authority]

resolveBashQuoteAuthority :: ShippedSources -> HscEnv
  -> Map.Map (String,String) CanonicalInterfaceAdmission -> CapturedInterfaceInputs -> IO BashQuoteAuthority
resolveBashQuoteAuthority sources env admitted captured = do
  selected <- forM bashQuoteRecipe $ \(owner,occurrence,source) -> do
      resolved <- resolveShippedHomeModuleWithEvidence sources env admitted owner source
      let refuse detail = fail ("literal Bash source authority refused: " ++ owner ++ ": " ++ detail)
      actual <- case resolved of
        Right (actual,ShippedPhysicalSource) -> pure actual
        Right (actual,ShippedCapturedSource) -> pure actual
        Right (actual,ShippedCanonicalSource CanonicalSourceOrigin _) -> pure actual
        Right (_,origin) -> refuse ("unsupported origin " ++ show origin)
        Left cause -> refuse (show cause)
      external <- hscEPS env
      interface <- maybe (fail "literal Bash lacks its loaded selected interface") pure
        (lookupIfaceByModule (hsc_HUG env) (eps_PIT external) actual)
      unless (mi_module interface == actual && mi_src_hash interface == fingerprintByteString source)
        (fail "literal Bash loaded another source or interface owner")
      let selected = Map.lookup (unitString (moduleUnit actual),moduleNameString (moduleName actual)) admitted
      case selected of
        Just (ModuleInterfaceAdmission proof) -> do
          unless (isSourceOriginal (canonicalOrigin proof))
            (fail "literal Bash requires original source authority")
          let (artifact,_,_) = canonicalInterfaceInput proof
          verified <- either fail pure (selectVerifiedExactInterfaceProducts captured [artifact])
          expected <- case verified of
            [original] -> pure (snd (verifiedExactInterface original))
            _ -> fail "literal Bash lost its selected interface capture"
          unless (sameRecipeInterface expected interface)
            (fail "literal Bash interface differs from its selected captured owner")
        Just (LocalInterfaceAdmission _) -> fail "literal Bash cannot borrow native declaration authority"
        Nothing -> pure ()
      name <- case [name | name <- concatMap availNames (mi_exports interface)
        , nameModule_maybe name == Just actual, occNameString (nameOccName name) == occurrence] of
        [name] -> pure name
        _ -> fail ("literal Bash lacks its unique defining export: " ++ owner ++ "." ++ occurrence)
      thing <- lookupType env name
      case thing of
        Just (AnId identifier) | idName identifier == name -> pure ()
        _ -> fail "literal Bash export lacks its hydrated identifier"
      retained <- evaluate interface
      pure (name,(retained,selected))
  case NonEmpty.toList selected of
    [(quoter,q),(command,c),(pack,t)] -> pure (BashQuoteAuthority quoter command pack [q,c,t])
    _ -> fail "literal Bash authority lost a required owner"

-- HsString has the same String payload as the shipped quoteExp's StringL.
-- It is not an overloaded literal and does not interpret shell interpolation.
bashQuoteExpression :: BashQuoteAuthority -> FastString -> HsExpr GhcPs
bashQuoteExpression authority source =
  let command = bqaCommandName authority
      pack = bqaTextPackName authority
  in
  HsApp noExtField (nlHsVar (Exact command))
    (noLocA (HsApp noExtField (nlHsVar (Exact pack))
      (noLocA (HsLit noExtField (HsString NoSourceText source)))))
