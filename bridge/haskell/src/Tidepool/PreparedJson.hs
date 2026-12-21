{-# LANGUAGE TemplateHaskell #-}

module Tidepool.PreparedJson
  ( JsonAuthority, JsonSpec(..), JsonError(..)
  , classifyJson, resolveJsonAuthority, resolveJsonAuthorityWithCanonicalInterfaces
  , JsonSourceOrigins, JsonSourceOriginFailure(..), captureCompletedJsonSourceOrigins
  , resolveJsonAuthorityWithCompletedSources
  , jsonAuthorityLayout, jsonAuthorityModules, jsonValueLayoutForType
  ) where

import Control.Monad (void, forM_, unless)
import Control.Exception (Exception, throwIO)
import Control.Concurrent.MVar (MVar)
import GHC.Types.Name.Cache (NameCache(nsUniqChar,nsNames), OrigNameCache)
import qualified Crypto.Hash.SHA256 as SHA256
import Numeric (showHex)
import System.Directory (getTemporaryDirectory)
import Data.Bifunctor (first)
import Data.ByteString (ByteString)
import Data.ByteString qualified as BS
import Data.List (find)
import Data.Map.Strict qualified as Map
import Data.Text (Text)
import Data.Text qualified as Text
import GHC.Core.DataCon (DataCon, dataConName, dataConOrigArgTys)
import GHC.Core.TyCo.Rep (Scaled(..), Type)
import GHC.Core.TyCon (tyConDataCons)
import GHC.Core.Type (splitFunTys, splitTyConApp_maybe)
import GHC.Core.TyCon qualified
import GHC.Driver.Env (HscEnv, hsc_HPT, hsc_home_unit, hsc_NC)
import GHC.Driver.Env.Types (hsc_unit_env)
import GHC.Types.Id (Id, idType, isDeadEndId)
import GHC.Types.Name (isExternalName, nameModule_maybe, nameOccName)
import GHC.Types.Name.Occurrence (occNameString)
import GHC.Types.PkgQual (PkgQual(OtherPkg))
import GHC.Types.Var (varName)
import GHC.Unit.Finder (FindResult(..), findImportedModule)
import GHC.Unit.Module (Module, mkModuleName, moduleName, moduleNameString, moduleUnit)
import GHC.Unit.Env (ue_units)
import GHC.Unit.Info (PackageName(..))
import GHC.Unit.Home (homeUnitAsUnit)
import GHC.Unit.Home.ModInfo (HomeModInfo(..), lookupHpt)
import GHC.Unit.Module.ModDetails (md_types)
import GHC.Unit.Module.ModIface (mi_module, mi_hsc_src, set_mi_extra_decls)
import GHC.Types.SourceFile (HscSource(HsSrcFile))
import Tidepool.ExactHydration (ExactIfaceArtifact(..), serializeOriginalInterface)
import GHC.Unit.State (lookupPackageName)
import GHC.Unit.Types (Unit, unitString)
import GHC.Types.TypeEnv (typeEnvTyCons)
import GHC.Data.FastString (fsLit)
import GHC.Utils.Outputable (ppr, showSDocUnsafe)
import Tidepool.ExecutionSchema (JsonLayout(..))
import Tidepool.ExactScope
  ( CanonicalInterfaceAdmission(..), CanonicalInterfaceProof, CanonicalOrigin(..)
  , canonicalInterfaceInput, canonicalOrigin, canonicalRequirements
  , admittedInterfaceSourceSha256
  , captureCanonicalMetadata, capturedCanonicalMetadataProof
  , ShippedSources, ShippedHomeModuleRefusal, resolveShippedHomeModuleWithEvidence )
import Tidepool.ExtractUtil (trySynchronous)
import Tidepool.FinalizedModuleArtifacts (localFinalizedInterface)
import Tidepool.Logging (LogValue(..), LogField, readLogger, logTrace)
import Language.Haskell.TH.Syntax (addDependentFile, lift, loc_filename, location, runIO)
import System.FilePath (takeDirectory, (</>))

shippedValueSource :: ByteString
shippedValueSource = BS.pack $(do
  here <- loc_filename <$> location
  let source = takeDirectory here </> ".." </> ".." </> "lib" </> "Tidepool" </> "Aeson" </> "Value.hs"
  addDependentFile source
  lift . BS.unpack =<< runIO (BS.readFile source))

shippedScientificSource :: ByteString
shippedScientificSource = BS.pack $(do
  here <- loc_filename <$> location
  let source = takeDirectory here </> ".." </> ".." </> "lib" </> "Tidepool" </> "Aeson" </> "Scientific.hs"
  addDependentFile source
  lift . BS.unpack =<< runIO (BS.readFile source))

-- Only completed source admissions are retained, never an earlier phase's
-- DataCons or permission to execute its source/native bodies.
data JsonSourceOrigins = JsonSourceOrigins !(Char,MVar OrigNameCache)
  !CanonicalInterfaceProof !CanonicalInterfaceProof

data JsonSourceOriginFailure
  = JsonSourceIssuerMismatch
  | JsonSourceOwnerMismatch (String,String)
  | JsonSourceHomeMissing (String,String)
  | JsonSourceInterfaceMismatch (String,String) String String
  | JsonScientificRequirementMismatch String (Maybe String)
  | JsonSelectedOriginConflict (String,String)
  deriving (Eq,Show)
instance Exception JsonSourceOriginFailure

captureCompletedJsonSourceOrigins :: HscEnv
  -> Map.Map (String,String) CanonicalInterfaceProof -> IO (Maybe JsonSourceOrigins)
captureCompletedJsonSourceOrigins environment completed = do
  let unit = unitString (homeUnitAsUnit (hsc_home_unit environment))
  case (Map.lookup (unit,"Tidepool.Aeson.Value") completed,
        Map.lookup (unit,"Tidepool.Aeson.Scientific") completed) of
    (Just value,Just scientific) -> do
      valueMetadata <- captureCanonicalMetadata Nothing value
      scientificMetadata <- captureCanonicalMetadata Nothing scientific
      let origins = JsonSourceOrigins (jsonNameCache environment)
            (capturedCanonicalMetadataProof valueMetadata) (capturedCanonicalMetadataProof scientificMetadata)
      _ <- checkedJsonSourceOrigins environment origins
      pure (Just origins)
    _ -> pure Nothing

jsonNameCache :: HscEnv -> (Char,MVar OrigNameCache)
jsonNameCache environment = (nsUniqChar (hsc_NC environment),nsNames (hsc_NC environment))

checkedJsonSourceOrigins :: HscEnv -> JsonSourceOrigins
  -> IO (Map.Map (String,String) CanonicalInterfaceAdmission)
checkedJsonSourceOrigins environment (JsonSourceOrigins issuer value scientific) = do
  unless (issuer == jsonNameCache environment) (throwIO JsonSourceIssuerMismatch)
  let artifact proof = let (selected,_,_) = canonicalInterfaceInput proof in selected
      owner selected = (exactUnit selected,exactModule selected)
      valueArtifact = artifact value
      scientificArtifact = artifact scientific
      required = Map.lookup (owner scientificArtifact) (canonicalRequirements value)
  unless (required == Just (exactSha256 scientificArtifact))
    (throwIO (JsonScientificRequirementMismatch (exactSha256 scientificArtifact) required))
  directory <- getTemporaryDirectory
  forM_ [("Tidepool.Aeson.Value",value),("Tidepool.Aeson.Scientific",scientific)] $ \(name,proof) -> do
    let selected = artifact proof
        key = owner selected
    unless (key == (unitString (homeUnitAsUnit (hsc_home_unit environment)),name)
        && case canonicalOrigin proof of SourceOriginal _ -> True; _ -> False)
      (throwIO (JsonSourceOwnerMismatch key))
    home <- maybe (throwIO (JsonSourceHomeMissing key)) pure
      (lookupHpt (hsc_HPT environment) (mkModuleName name))
    unless ((unitString (moduleUnit (mi_module (hm_iface home))),moduleNameString (moduleName (mi_module (hm_iface home)))) == key
        && mi_hsc_src (hm_iface home) == HsSrcFile)
      (throwIO (JsonSourceOwnerMismatch key))
    bytes <- serializeOriginalInterface environment directory (set_mi_extra_decls Nothing (hm_iface home))
    let actual = concatMap (\byte -> let hex = showHex byte "" in if length hex == 1 then '0':hex else hex) (BS.unpack (SHA256.hash bytes))
    unless (actual == exactSha256 selected)
      (throwIO (JsonSourceInterfaceMismatch key (exactSha256 selected) actual))
  pure (Map.fromList [(owner (artifact proof),ModuleInterfaceAdmission proof) | proof <- [value,scientific]])

resolveJsonAuthorityWithCompletedSources :: ShippedSources -> HscEnv
  -> Map.Map (String,String) CanonicalInterfaceAdmission -> Maybe JsonSourceOrigins
  -> IO (Maybe JsonAuthority)
resolveJsonAuthorityWithCompletedSources sources environment selected Nothing =
  resolveJsonAuthorityWithCanonicalInterfaces sources environment selected
resolveJsonAuthorityWithCompletedSources sources environment selected (Just origins) = do
  completed <- checkedJsonSourceOrigins environment origins
  forM_ (Map.toAscList completed) $ \(owner,proof) ->
    forM_ (Map.lookup owner selected) $ \existing ->
      unless (sourceFacts existing == sourceFacts proof)
        (throwIO (JsonSelectedOriginConflict owner))
  -- This proof view is private to intrinsic authentication. It cannot widen
  -- the caller's SOURCE selection or native product inventory.
  resolveJsonAuthorityWithCanonicalInterfaces sources environment (Map.union selected completed)
  where
    sourceFacts admission =
      let (artifact,_,packages) = case admission of
            ModuleInterfaceAdmission proof -> canonicalInterfaceInput proof
            LocalInterfaceAdmission proof -> localFinalizedInterface proof
      in (exactUnit artifact,exactModule artifact,exactSha256 artifact,
          exactRequirements artifact,packages,admittedInterfaceSourceSha256 admission)

data JsonAuthority = JsonAuthority Module Unit Module (JsonLayout DataCon) deriving stock (Eq)
instance Show JsonAuthority where
  show (JsonAuthority owner _ _ _) = showSDocUnsafe (ppr owner)

jsonAuthorityLayout :: JsonAuthority -> JsonLayout DataCon
jsonAuthorityLayout (JsonAuthority _ _ _ layout) = layout

-- Negative classification depends on these owners. Keeping them separately
-- avoids retaining a HOME constructor graph with unrelated package groups.
jsonAuthorityModules :: JsonAuthority -> (Module, Unit, Module)
jsonAuthorityModules (JsonAuthority owner textUnit eitherOwner _) = (owner,textUnit,eitherOwner)

resolveJsonAuthority :: ShippedSources -> HscEnv -> IO (Maybe JsonAuthority)
resolveJsonAuthority sources env = resolveJsonAuthorityWithCanonicalInterfaces sources env Map.empty

-- Source authentication covers the numeric interpretation as well as the
-- outer Value carrier. Package dependencies must come from the selected
-- installed owners; a same-shaped home shadow does not grant intrinsic authority.
resolveJsonAuthorityWithCanonicalInterfaces :: ShippedSources -> HscEnv
  -> Map.Map (String,String) CanonicalInterfaceAdmission -> IO (Maybe JsonAuthority)
resolveJsonAuthorityWithCanonicalInterfaces sources env admitted = do
  valueOwner <- resolveShippedHomeModuleWithEvidence sources env admitted "Tidepool.Aeson.Value" shippedValueSource
  scientificOwner <- resolveShippedHomeModuleWithEvidence sources env admitted "Tidepool.Aeson.Scientific" shippedScientificSource
  textOwner <- installed JsonText
  mapOwner <- installed JsonMap
  primitiveOwner <- installed JsonPrimitive
  integerOwner <- installed JsonInteger
  eitherOwner <- installed JsonEither
  let resolved = do
        (owner,_) <- first JsonValueSourceRefused valueOwner
        (scientific,_) <- first JsonScientificSourceRefused scientificOwner
        text <- textOwner
        map_ <- mapOwner
        primitive <- primitiveOwner
        integer <- integerOwner
        either_ <- eitherOwner
        hmi <- maybe (Left (JsonValueHomeMissing owner)) Right
          (lookupHpt (hsc_HPT env) (moduleName owner))
        tyCon <- maybe (Left (JsonValueTypeMissing owner)) Right
          (find (exact (Just (moduleUnit owner)) "Tidepool.Aeson.Value" "Value")
            (typeEnvTyCons (md_types (hm_details hmi))))
        layout <- maybe (Left (JsonValueLayoutMismatch owner)) Right
          (jsonValueLayoutForTyCon scientific text map_ primitive integer tyCon)
        pure (JsonAuthority owner (moduleUnit text) either_ layout)
  -- Observation cannot grant authority or replace the resolver's result.
  -- The shared logger bounds fields and ignores synchronous sink failures.
  void $ trySynchronous $ do
    logger <- readLogger "tidepool.compiler.json"
    logTrace logger "json.authority.resolve"
      (("home_unit",LogText (unitString (homeUnitAsUnit (hsc_home_unit env)))) : jsonResolutionFields resolved)
  pure (either (const Nothing) Just resolved)
 where
  installed dependency =
    let (package,name) = jsonDependencyModule dependency
    in case lookupPackageName
        (ue_units (hsc_unit_env env)) (PackageName (fsLit package)) of
      Nothing -> pure (Left (JsonDependencyPackageMissing dependency))
      Just unit -> do
        found <- findImportedModule env (mkModuleName name) (OtherPkg unit)
        pure $ case found of
          Found _ owner -> Right owner
          FoundMultiple _ -> Left (JsonDependencyModuleMissing dependency JsonModuleAmbiguous)
          NoPackage _ -> Left (JsonDependencyModuleMissing dependency JsonModulePackageUnavailable)
          NotFound {} -> Left (JsonDependencyModuleMissing dependency JsonModuleNotFound)

data JsonDependency = JsonText | JsonMap | JsonPrimitive | JsonInteger | JsonEither
  deriving (Show)

data JsonModuleFailure = JsonModuleAmbiguous | JsonModulePackageUnavailable | JsonModuleNotFound
  deriving (Show)

data JsonAuthorityRefusal
  = JsonValueSourceRefused ShippedHomeModuleRefusal
  | JsonScientificSourceRefused ShippedHomeModuleRefusal
  | JsonDependencyPackageMissing JsonDependency
  | JsonDependencyModuleMissing JsonDependency JsonModuleFailure
  | JsonValueHomeMissing Module
  | JsonValueTypeMissing Module
  | JsonValueLayoutMismatch Module

jsonDependencyModule :: JsonDependency -> (String,String)
jsonDependencyModule dependency = case dependency of
  JsonText -> ("text","Data.Text.Internal")
  JsonMap -> ("containers","Data.Map.Internal")
  JsonPrimitive -> ("ghc-prim","GHC.Types")
  JsonInteger -> ("ghc-bignum","GHC.Num.Integer")
  JsonEither -> ("ghc-internal","GHC.Internal.Data.Either")

jsonResolutionFields :: Either JsonAuthorityRefusal JsonAuthority -> [LogField]
jsonResolutionFields result = case result of
  Right authority -> [("outcome",LogText "resolved"),("owner",LogText (show authority))]
  Left refusal -> ("outcome",LogText "unavailable") : case refusal of
    JsonValueSourceRefused failure ->
      reason "value_source_refused" [("detail",LogText (show failure))]
    JsonScientificSourceRefused failure ->
      reason "scientific_source_refused" [("detail",LogText (show failure))]
    JsonDependencyPackageMissing dependency ->
      reason "dependency_package_missing" (dependencyFields dependency)
    JsonDependencyModuleMissing dependency failure ->
      reason "dependency_module_missing"
        (("lookup",LogText (show failure)) : dependencyFields dependency)
    JsonValueHomeMissing owner -> reason "value_home_missing" (ownerFields owner)
    JsonValueTypeMissing owner -> reason "value_type_missing" (ownerFields owner)
    JsonValueLayoutMismatch owner -> reason "value_layout_mismatch" (ownerFields owner)
 where
  reason label fields = ("reason",LogText label) : fields
  ownerFields owner = [("owner",LogText (showSDocUnsafe (ppr owner)))]
  dependencyFields dependency = let (package,name) = jsonDependencyModule dependency
    in [("package",LogText package),("module",LogText name)]

data JsonSpec = DecodeJson DataCon DataCon DataCon
  | EncodeJson DataCon
  deriving stock (Eq)
data JsonError = InvalidJsonType Text | BottomingJsonDefinition Text
  deriving stock (Eq, Show)

classifyJson :: JsonAuthority -> Id -> Either JsonError (Maybe JsonSpec)
classifyJson authority@(JsonAuthority owner textUnit eitherOwner _) binder
  | not (isExternalName name) || nameModule_maybe name /= Just owner = Right Nothing
  | occurrence /= "eitherDecodeValue" && occurrence /= "encodeValue" = Right Nothing
  | isDeadEndId binder = Left (BottomingJsonDefinition label)
  | otherwise = case (occurrence, splitFunTys (idType binder)) of
      ("eitherDecodeValue", ([Scaled _ argument], result))
        | Just textConstructor <- textConstructorOf argument
        , Just (eitherTyCon, [failure, success]) <- splitTyConApp_maybe result
        , exact (Just (moduleUnit eitherOwner)) "GHC.Internal.Data.Either" "Either" eitherTyCon
        , isText failure, isValue success
        , Just _ <- jsonLayoutForValue success
        , Just left <- named "Left" (tyConDataCons eitherTyCon)
        , Just right <- named "Right" (tyConDataCons eitherTyCon) ->
            Right (Just (DecodeJson textConstructor left right))
      ("encodeValue", ([Scaled _ argument], result))
        | isValue argument
        , Just textConstructor <- textConstructorOf result
        , Just _ <- jsonLayoutForValue argument ->
            Right (Just (EncodeJson textConstructor))
      _ -> Left (InvalidJsonType (label <> ": " <> Text.pack (showSDocUnsafe (ppr (idType binder)))))
 where
  name = varName binder
  occurrence = occNameString (nameOccName name)
  label = Text.pack (showSDocUnsafe (ppr name))
  isText ty = case splitTyConApp_maybe ty of
    Just (tyCon, []) -> exact (Just textUnit) "Data.Text.Internal" "Text" tyCon
    _ -> False
  textConstructorOf ty = case splitTyConApp_maybe ty of
    Just (tyCon, []) | exact (Just textUnit) "Data.Text.Internal" "Text" tyCon ->
      case tyConDataCons tyCon of
        [constructor] -> Just constructor
        _ -> Nothing
    _ -> Nothing
  isValue ty = case splitTyConApp_maybe ty of
    Just (tyCon, []) -> exact (Just (moduleUnit owner)) "Tidepool.Aeson.Value" "Value" tyCon
    _ -> False
  jsonLayoutForValue = jsonValueLayoutForType authority
  named wanted = find ((== wanted) . occNameString . nameOccName . dataConName)

-- | Validate the complete shipped Value representation from the selected
-- authority. This is shared by the intrinsic recognizer and host mounts so a
-- matching outer @Value@ TyCon cannot authorize a different layout.
jsonValueLayoutForType :: JsonAuthority -> Type -> Maybe (JsonLayout DataCon)
jsonValueLayoutForType (JsonAuthority owner _ _ layout) valueType = do
  (valueTyCon, []) <- splitTyConApp_maybe valueType
  if not (exact (Just (moduleUnit owner)) "Tidepool.Aeson.Value" "Value" valueTyCon)
    then Nothing
    else Just layout

jsonValueLayoutForTyCon :: Module -> Module -> Module -> Module -> Module
  -> GHC.Core.TyCon.TyCon
  -> Maybe (JsonLayout DataCon)
jsonValueLayoutForTyCon scientificOwner textOwner mapOwner primitiveOwner integerOwner valueTyCon = do
  let valueCons = tyConDataCons valueTyCon
  objectCon <- named "Object" valueCons
  arrayCon <- named "Array" valueCons
  stringCon <- named "String" valueCons
  numberCon <- named "Number" valueCons
  boolCon <- named "Bool" valueCons
  mapTyCon <- soleFieldTyCon objectCon
  listTyCon <- soleFieldTyCon arrayCon
  textTyCon <- soleFieldTyCon stringCon
  ownedBy textOwner textTyCon
  ownedBy mapOwner mapTyCon
  ownedBy primitiveOwner listTyCon
  scientificTyCon <- soleFieldTyCon numberCon
  boolTyCon <- soleFieldTyCon boolCon
  ownedBy scientificOwner scientificTyCon
  ownedBy primitiveOwner boolTyCon
  let scientificCons = tyConDataCons scientificTyCon
  scientificCon <- named "Scientific" scientificCons
  [coefficientType, exponentType] <- pure (map scaledThing (dataConOrigArgTys scientificCon))
  (integerTyCon, []) <- splitTyConApp_maybe coefficientType
  (intTyCon, []) <- splitTyConApp_maybe exponentType
  ownedBy integerOwner integerTyCon
  ownedBy primitiveOwner intTyCon
  object <- named "Object" valueCons
  array <- named "Array" valueCons
  string <- named "String" valueCons
  number <- named "Number" valueCons
  bool <- named "Bool" valueCons
  null_ <- named "Null" valueCons
  bin <- named "Bin" (tyConDataCons mapTyCon)
  tip <- named "Tip" (tyConDataCons mapTyCon)
  true_ <- named "True" (tyConDataCons boolTyCon)
  false_ <- named "False" (tyConDataCons boolTyCon)
  cons <- named ":" (tyConDataCons listTyCon)
  nil <- named "[]" (tyConDataCons listTyCon)
  is <- named "IS" (tyConDataCons integerTyCon)
  ip <- named "IP" (tyConDataCons integerTyCon)
  in_ <- named "IN" (tyConDataCons integerTyCon)
  text <- case tyConDataCons textTyCon of [constructor] -> Just constructor; _ -> Nothing
  int <- named "I#" (tyConDataCons intTyCon)
  pure JsonLayout
    { jsonObject = object, jsonArray = array, jsonString = string, jsonNumber = number
    , jsonBool = bool, jsonNull = null_, jsonMapBin = bin, jsonMapTip = tip
    , jsonTrue = true_, jsonFalse = false_, jsonCons = cons, jsonNil = nil
    , jsonScientific = scientificCon, jsonIntegerSmall = is, jsonIntegerPositive = ip
    , jsonIntegerNegative = in_, jsonText = text, jsonInt = int }
 where
  ownedBy owner tyCon
    | nameModule_maybe (GHC.Core.TyCon.tyConName tyCon) == Just owner = Just ()
    | otherwise = Nothing
  named wanted = find ((== wanted) . occNameString . nameOccName . dataConName)
  soleFieldTyCon constructor = case dataConOrigArgTys constructor of
    [Scaled _ field] -> fst <$> splitTyConApp_maybe field
    _ -> Nothing
  scaledThing (Scaled _ ty) = ty

exact :: Maybe Unit -> String -> String -> GHC.Core.TyCon.TyCon -> Bool
exact expectedUnit definingModule occurrence tyCon =
  occNameString (nameOccName (GHC.Core.TyCon.tyConName tyCon)) == occurrence
    && case nameModule_maybe (GHC.Core.TyCon.tyConName tyCon) of
      Just owner -> moduleNameString (moduleName owner) == definingModule
        && maybe True (== moduleUnit owner) expectedUnit
      Nothing -> False
