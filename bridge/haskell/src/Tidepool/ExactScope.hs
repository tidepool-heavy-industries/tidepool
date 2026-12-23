{-# LANGUAGE OverloadedStrings #-}
{-# LANGUAGE RankNTypes #-}
{-# LANGUAGE ScopedTypeVariables #-}

module Tidepool.ExactScope
  ( ExactScope, scopeManifestPath, scopeRequestSha256, scopeProducerSha256, scopeSemanticSha256, scopeLexical, scopeProducts, scopeRecipeOriginals, scopeExecutionGraphs, scopeExecutionOwners, scopePurpose, scopeRequestTypes, scopeSourceSelectedOwners, scopePublishedSourceOriginals, scopeCompletedSourceOriginals, scopeInterfaces, scopeInterfaceEvidence
  , extendExactScopeInputs, extendExactScopeGeneration, ExactScopePurpose(..), ExactScopeOriginal(..), ExactProduct(..), ExactOriginalGroup(..), SourceSelectedOriginals(..), encodeSourceSelectedOriginals, writeWorldSourceSelection, revalidateSourceSelectedOriginals
  , ActivationPreviewAdmission(..), scopeActivationPreview, previewOriginalTarget, scopePreviewSourceDomain
  , ExactInterfaceEvidence(..), CanonicalOrigin(..), CanonicalInterfaceProof, CanonicalSourceImport, bindCanonicalProofInputs, CanonicalCoreArtifact
  , CanonicalInterfaceAdmission(ModuleInterfaceAdmission, LocalInterfaceAdmission), scopeCanonicalInterfaces, scopeSourceOriginalInterfaces, scopeModuleInterfaceProofs
  , admittedInterfaceHomeUnits, admittedInterfaceSourceSha256, ShippedSources(..), resolveShippedHomeModule, resolveShippedHomeModuleWithEvidence, ShippedHomeModuleRefusal(..), ShippedHomeModuleOrigin(..), CanonicalAdmissionKind(..)
  , admittedInterfaceRequirements, admittedInterfaceCore, captureCanonicalProofs, CanonicalInterfaceUse(..), CapturedCanonicalMetadata, captureCanonicalMetadata, captureRecompiledMetadata, capturedCanonicalMetadataProof, canonicalProofInterfaceBytes, canonicalProofInterfaceBody, canonicalProofOriginalBytes, canonicalProofOriginalBody, relocateCanonicalInterfaceProof, revalidateCanonicalProofInputs
  , captureSourceOriginals, originalSourceImports
  , validateCanonicalInterfaceProof, validateCandidateCanonicalInterfaceProof
  , validateCandidateNativeCensus, CandidateNativeCensusFailure(..)
  , canonicalCertificatePath, canonicalCertificateSha256, sameCanonicalCertificate, canonicalCoreArtifact, canonicalInterfaceInput
  , canonicalCorePath, canonicalCoreSha256, canonicalHomeUnits, canonicalSourceSha256
  , canonicalRequirements, canonicalOrigin, canonicalSourceImports, isSourceOriginal, normalizeInterfaceEvidence
  , canonicalProofMatchesOwner
  , scopeIncludePaths
  , lookupModuleRowDonor, publishModuleRowDonor, moduleRowRetention
  , SupportEncodingKey, reuseSupportEncoding, acquireWorldPackageRelation, reuseWorldDependencyEncoding
  , ExactInputOwner, newExactInputOwner, readExactScopeWithOwner
  , WorldInputReader, newWorldInputReader, worldIfaceDecoder
  , WorldPrimaryDecoder, newWorldPrimaryDecoder, newWorldAdmissionReader
  , InputRetentionLimits, optionalInputByteLimit, originalImageCountLimit
  , exactInputRetentionLimits, commitWorldInputRetention
  , WorldPayloads, emptyWorldPayloads, retainWorldPayload, releaseWorldPayload
  , readExactScope, ExactScopeValidationReason(..), revalidateExactScope, revalidateExactScopesAt, validateExactScopeEnvironment, ExactScopeRequestFailure(..), validateExactScopeRequest, scopeValueInterfaces
  , scopeInterfaceBytes, scopeInterfaceToken, scopeOriginalBytes, readScopedInterfaces, readScopedInterfaceClosure, admittedInterfaceCoreBytes, admittedInterfaceCoreBody
  , extendSourceSelectedOriginals
  , FreshOutputSeals, emptyFreshOutputSeals, freshOutputSealsFromWrites, appendOfferedPackageInterfaces, chargeHeldProducts, writeFreshOutputStream, appendFreshOutputSeals, freshOutputSealFacts
  , revalidateExactScopesAtWithOutputs
  , extendExactExecutionSources, extendExactExecutionSourcesWithinBudget
  , scopeExecutionNativeOwners
  , scopeAvailableOriginalProducts, scopeAvailableNativeInputs, scopeWithheldNativeBinders, scopeAvailableNativeGroupObservations, scopeHistoricalNativeGroups, scopeNativeSourceRequirements, originalCarrier, scopeNativeOriginalResolution
  , originalGroupFromProjected
  , WorldInputFacts, WorldInputPayload, worldInputsPayload, CapturedWorldSources, WorldSourceRoot
  , WorldBinding, WorldBindingRow, worldInputsBindingScope, worldInputsBindings
  , WorldTypeClosureEntry, readWorldTypeInputs, mergeWorldTypeInputs
  , worldTypeEntryArtifact, worldTypeEntryVerifiedInterface, worldTypeEntryInterface, worldTypeEntryPackages, worldTypeEntryEvidence, worldTypeEntryInterfaceBody, worldTypeCanonicalInterfaceAdmission
  , WorldDeclarationBasis(..), VerifiedWorldDeclarationSurface, hydrateWorldDeclarationInputs, verifiedWorldDeclarationSourceHomes
  , verifiedWorldDeclarationInterface, verifiedWorldDeclarationExports, verifiedWorldDeclarationTypeInputs
  , worldBindingSymbol, worldBindingSessionVar, worldBindingScope, worldBindingGeneration, worldBindingRow
  , worldBindingRowInterface, worldBindingCertifiedArtifact, worldBindingCompilerReceipt, worldBindingRowFactCID
  , worldBindingInterfaceArtifact, readWorldBindingInputs, worldHasSelectedSource, worldHasSelectedPrimary, worldPrimaryKeysCoveredBy
  , WorldCellOperandInputs, WorldCellOperandExposure(..), readWorldCellOperandWithOwner, worldCellOperandIdentity
  , worldCellOperandExposure, worldCellOperandBinding, worldCellOperandInterface
  , worldCellOperandBody, worldCellOperandPackages, worldCellOperandTypes, worldCellOperandCapturedInputs
  , worldInputsIdentity, worldInputsIdentityBytes, worldInputsCompilerIdentity, worldInputsCompilerIdentityBytes, worldInputsProducer, worldInputsProfile, worldInputsSources
  , NativeCoverage(CompleteNative), nativeFragments, extendNativeCoverage, nativeFragmentGroups, nativeCoverageContains
  , WorldOriginalReference, worldOriginalReferenceFor, worldOriginalInputFor, worldOriginalReferenceOwner, worldOriginalReferenceBindings
  , worldInputsSourceModuleHints, worldInputsSamePrimary, worldInputsRetainedCharge, worldInputCharges, WorldInputCharges(..), worldInputsPrimaryIsEmpty
  , WorldLexicalSurface, WorldDeclarationSurface, worldInputsLexicalSurface
  , WorldObservationProfile(..), WorldObservationScaffold, worldLexicalObservation
  , worldObservationProfile, worldObservationFragment, worldObservationImports, worldObservationRequestTypes, worldObservationInputType
  , worldLexicalImportLines, worldLexicalDeclaration, worldLexicalUnavailableValues, worldDeclarationInterface
  , worldSourceRoots, worldSourceDomainSha256, worldSourceOrigin, worldSourceFiles
  , readWorldInputsWithOwner, readWorldSuccessorWithOwner, WorldSuccessorInputs
  , worldSuccessorFacts, worldSuccessorChangedAliases, decodeWorldSources, readWorldStringMap
  , WorldInputsFailure(..), WorldInputsFailureCause(..)
  ) where

import Codec.CBOR.Decoding
import Codec.CBOR.Read (deserialiseFromBytes)
import qualified Codec.CBOR.Encoding as E
import Codec.CBOR.Write (toStrictByteString)
import Control.Exception (Exception, IOException, try, throwIO, evaluate, mask, catch)
import Control.Concurrent.MVar (MVar, newMVar, modifyMVarMasked, readMVar)
import Control.Monad.State.Strict (StateT(..), runStateT, get, put, lift)
import Control.Monad (foldM, forM, forM_, replicateM, unless, when, void)
import qualified Crypto.Hash.SHA256 as SHA
import qualified Crypto.Hash as Crypto
import qualified Data.ByteString as BS
import qualified Data.ByteString.Lazy as BL
import Data.Char (isHexDigit, isSpace)
import Data.IORef (IORef, newIORef, readIORef, modifyIORef', writeIORef)
import Data.List (isPrefixOf, foldl')
import Data.Maybe (isJust, isNothing, maybeToList)
import qualified Data.Text as T
import qualified Data.Text.Encoding as TE
import Data.Bits (shiftL, testBit, popCount)
import qualified Data.Map.Strict as Map
import qualified Data.Set as Set
import GHC.Driver.Env (HscEnv, hsc_home_unit, hsc_HPT)
import GHC.Unit.Home.ModInfo (lookupHpt, hm_iface)
import GHC.Types.PkgQual (PkgQual(NoPkgQual))
import GHC.Unit.Finder (FindResult(..), findImportedModule)
import GHC.Unit.Home (homeUnitAsUnit)
import GHC.Unit.Module (Module, mkModuleName, moduleName, moduleNameString, moduleUnit)
import GHC.Unit.Module.Location (ml_hs_file)
import GHC.Unit.Types (unitString)
import Data.Unique (Unique, newUnique)
import Data.Word (Word32, Word64)
import Numeric (showHex)
import System.FilePath (isAbsolute, takeDirectory, (</>))
import Tidepool.BoundedRead (readFileAtMost, FileObservations, FileObservation(..), withFileObservations, observeFile, fileObservationTotals)
import System.IO (IOMode(WriteMode), withBinaryFile)
import System.IO.Error (isUserError)
import System.Environment (lookupEnv)
import Text.Read (readMaybe)
import Tidepool.ExactHydration (ExactIfaceArtifact(..), sameExactInterfaceIdentity, checkedValueOwner, CheckedTemplateInterface(..), RequestIfaceDecoder, newRequestIfaceDecoder, newAdmissionIfaceDecoder, pruneRequestIfaceDecoder, CapturedInterfaceInputs, readCapturedExactIfaceArtifacts, readCapturedExactIfaceClosureWithCheckedValues, selectVerifiedExactInterfaceProducts, VerifiedExactInterface, verifiedExactInterface, verifiedExactInterfaceBody, capturedInterfaceInputs, hydratedExactEnvironment, hydratedExactInputs, admitCheckedValueInterface, admitCheckedValueInputs, HydratedInterfaceClosure, mergeHydratedInterfaceClosures, PackageFinderFacts, hydrateClosedSourceHomes, hydrateInterfaceInputsWithPrior, emptyHydratedInterfaceClosure)
import GHC.Unit.Module.ModIface (ModIface, mi_module)
import Tidepool.ExactHydration (ActivationPreviewTarget(..), validateActivationPreviewTarget)
import Tidepool.ArtifactBytes (ArtifactBytes, captureArtifactBytes, FileOffer, deliverArtifact, DeliveredArtifact, deliveredBody, deliveredByHost, artifactBytes, artifactDigestBytes, artifactSha256, checkArtifactSeal)
import Tidepool.RequestInputs
  ( RetainedBodies, emptyRetainedBodies, retainedBodyBytes, retainInputBodies
  , releaseInputBodies, continueWithRetainedBodies, extendOriginalContent )
import Tidepool.RequestInputs (RequestOriginalInputs, RequestInputReader, RequestInputTokenReader, withCapturedRequestInputTokens, capturedRequestInputToken, requestInputRetained, requestInputCount, retainRequestEncodedBytes, captureRequestInputs, captureRequestInputTokens, mergeRequestInputs, aliasRequestInputs, capturedRequestInput, CapturedOriginalContent, emptyCapturedOriginalContent, OriginalInputReference(..), selectedOriginalContent, capturedOriginalContentBytes, capturedOriginalContentKeys, mergeCapturedOriginalContent, requestCaptureByteLimit, requestInputBytes, requestInputBodies, transferRequestInputBodies, editDirectRequestInputBodies)
import Tidepool.Session (Generation(..), SessionModule(..), SessionModuleKind(..), parseSessionModule, isReservedSessionModuleName, sessionModuleString)
import Tidepool.DeclarationJoin (DeclarationExport(..), decodeDeclarationExports, interfaceExports, normalizeDeclarationExports)
import Tidepool.CheckedCell
  ( CheckedSignature(..), RequestTypeSignatures, RequestHelperRecipe(..), decodeCheckedSignature, decodeRequestTypeSignatures, encodeCheckedSignature, encodeRequestTypeSignatures
  , validateCheckedTypeWitnessBytes )
import System.Mem.StableName (makeStableName)
import Tidepool.ExecutionEncode (ModuleProductDonor, moduleProductDonorOwner, moduleProductDonorCharge)
import qualified Tidepool.ExecutionSchema as Schema
import Tidepool.ExecutionSchema
  ( SymbolIdentity(..), ProjectedGroup(..), ProjectedGroupBody(..), GlobalDecl(..) )
import Tidepool.ModuleCandidates
  ( CandidateGroup(..), CandidateGlobal(..), ModuleCandidate(..)
  , candidateCertificatePath, candidateCertificateSha256, candidateCoreDescriptor, candidateExecutionSources
  , candidateNativeCensusPath, candidateNativeCensusSha256 )
import Tidepool.ExecutionSource
  ( ExecutionSourceGraph(..), executionGraphBytes, executionGraphSha256, ExecutionSourceIdentity(..), ExecutionSourceOwner(..)
  , ExecutionSourceRef(..), ExecutionSourceNode(..), decodeExecutionSourceDescriptors, decodeExecutionSourceReferences
  , readExecutionSourceGraphsWithFacts, decodeExecutionSourceBody, executionSourceGraphsFit
  , ExecutionSourceFailure(..), executionIdentityKey, executionSourceClosure, executionSourceOriginalNode
  , executionSourceOriginalClosure )
import Tidepool.LocalNativeDeclaration
  ( LocalNativeDeclarationAdmission, localNativeOwner, localNativeProof )
import Tidepool.PackageWitness
  ( PackageRootSource, observationPackageSource, PackageInputs, PackageRelation, PackageRelationKey
  , packageRelationProbe, packageRelationCharge, packageProductCount, packageProductBytes
  , OfferedPackageInterface, offeredPackageSeal
  , AdmittedPackageImports, PackageImportEvidence, decodeCapturedPackageImportsWithTiming, emptyAdmittedPackageImports, extendAdmittedPackageImportsWith, extendAdmittedPackageImportsWithFacts
  , revalidateAdmittedPackageImports, validateAdmittedPackageSelection )
import Tidepool.OwnedInputTransport (OriginalInputKind(..), OriginalInputImage(..), InputAcquisition(..), decodeInputAcquisition)
import Tidepool.NativeOriginalCensus
  ( OriginalNativeCensus, decodeOriginalNativeCensusBody, nativeCensusOwner
  , ExactOriginalGroup(..), nativeCensusExactGroups, selectNativeCensusGroups, nativeCensusSelectionMatches
  , nativeCensusRequirements, nativeCensusCanonicalCertificate
  , NativeGroupObservation, nativeCensusGroupObservations, selectNativeCensusGroupObservations )
import Tidepool.NativeOriginalCensus qualified as Native
import Tidepool.FinalizedModuleArtifacts
  ( FinalizedModuleArtifacts, finalizedLocalAdmissions, LocalFinalizedAdmission, localFinalizedInterface, localFinalizedHomeUnits
  , localFinalizedSourceSha256, localFinalizedRequirements, localFinalizedCore, localFinalizedInterfaceBody, localFinalizedPackageBody, localFinalizedCoreBody
  , revalidateLocalFinalizedAdmission )
import Tidepool.Timing (readTimingEnabled, readSummaryTimingEnabled, timeDetailPhase, emitCount, withValidationTiming)
import Tidepool.WorldSources (validateSourceFiles)
import qualified Tidepool.WorldSources as World
import Tidepool.DependencyEvidence
  ( DependencyEvidence(..), DependencySource(..), DependencyModule(..), DependencyImport(..), encodeDependencyEvidence
  , revalidateDependencyResolutions, WorldDependencyKey, worldDependencyKeyCharge, writeWorldSelectedEvidence
  , DependencyQualifier(..), renderDependencyQualifier, parseDependencyQualifier, revalidateDependencyEvidence, revalidateDependencySources )

data ExactScope = ExactScope
  { ownedScopeManifestPath :: FilePath
  , ownedScopeRequestSha256 :: String
  , ownedScopeProducerSha256 :: String
  , ownedScopeSemanticSha256 :: String
  , scopeInputs :: AdmittedScopeInputs
  , ownedScopeLexical :: [((String, String), [(String, String)])]
  , ownedScopeProducts :: [ExactScopeOriginal]
  , ownedScopeHistoricalGroups :: [(Native.HomeOwner, [NativeGroupObservation])]
  , ownedScopeNativeDependencies :: !NativeDependencyIndex
  , ownedScopeExecutionGraphs :: [ExecutionSourceGraph]
  , ownedScopeExecutionOwners :: [ExecutionSourceRef]
  , ownedScopePurpose :: ExactScopePurpose
  , ownedScopeRequestTypes :: Maybe (RequestHelperRecipe, RequestTypeSignatures)
  -- Request-local source proof roots are revalidated by subsequent stages;
  -- they are never serialized as baseline lexical authority.
  , ownedScopeSourceSelectedOwners :: Set.Set (String,String)
  , ownedScopePublishedSourceOriginals :: Set.Set (String,String)
  , ownedScopeSourceOriginalDependencies :: Set.Set (String,String)
  } deriving (Eq, Show)

-- Ordinary accessors expose facts without exporting record-update labels.
scopeManifestPath :: ExactScope -> FilePath
scopeManifestPath = ownedScopeManifestPath

scopeRequestSha256 :: ExactScope -> String
scopeRequestSha256 = ownedScopeRequestSha256

scopeProducerSha256 :: ExactScope -> String
scopeProducerSha256 = ownedScopeProducerSha256

scopeSemanticSha256 :: ExactScope -> String
scopeSemanticSha256 = ownedScopeSemanticSha256

scopeLexical :: ExactScope -> [((String, String), [(String, String)])]
scopeLexical = ownedScopeLexical

scopeProducts :: ExactScope -> [ExactProduct]
scopeProducts = map scopeOriginalProduct . ownedScopeProducts

-- Physical body availability and compiler namespace ownership are independent.
-- Only the request or a checked current-product receipt issues this distinction.
data ExactScopeOriginal = CompilerOriginal ExactProduct | PrivateNative ExactProduct
  deriving (Eq, Show)

data NativeInputClassification = CompilerOriginalInput | PrivateNativeInput

classifyOriginal :: NativeInputClassification -> ExactProduct -> ExactScopeOriginal
classifyOriginal CompilerOriginalInput = CompilerOriginal
classifyOriginal PrivateNativeInput = PrivateNative

scopeOriginalProduct :: ExactScopeOriginal -> ExactProduct
scopeOriginalProduct (CompilerOriginal product) = product
scopeOriginalProduct (PrivateNative product) = product

scopeRecipeOriginals :: ExactScope -> [ExactProduct]
scopeRecipeOriginals scope = [product | CompilerOriginal product <- ownedScopeProducts scope]

scopeExecutionGraphs :: ExactScope -> [ExecutionSourceGraph]
scopeExecutionGraphs = ownedScopeExecutionGraphs

scopeExecutionOwners :: ExactScope -> [ExecutionSourceRef]
scopeExecutionOwners = ownedScopeExecutionOwners

scopePurpose :: ExactScope -> ExactScopePurpose
scopePurpose = ownedScopePurpose

scopeRequestTypes :: ExactScope -> Maybe (RequestHelperRecipe, RequestTypeSignatures)
scopeRequestTypes = ownedScopeRequestTypes

scopeSourceSelectedOwners :: ExactScope -> Set.Set (String,String)
scopeSourceSelectedOwners = ownedScopeSourceSelectedOwners

scopePublishedSourceOriginals :: ExactScope -> Set.Set (String,String)
scopePublishedSourceOriginals = ownedScopePublishedSourceOriginals

scopeCompletedSourceOriginals :: ExactScope -> Set.Set (String,String)
scopeCompletedSourceOriginals scope = ownedScopePublishedSourceOriginals scope
  `Set.union` ownedScopeSourceOriginalDependencies scope

-- One checked purpose owns its admission and ordered search inputs. Native
-- request-type evidence is an independent wrapper, not another checked stage.
data ExactScopePurpose
  = NoCheckedPurpose
  | ExactInspectionPurpose [ExactIfaceArtifact] [FilePath]
  | ExactReloadInspectionPurpose [ExactIfaceArtifact] [FilePath]
  | ExactActivationPreviewPurpose ActivationPreviewAdmission [FilePath]
  deriving (Eq, Show)

-- Renderer issuance retains the original type and instance environment. It
-- grants no mounted-value, authored completion or invocation authority.
data ActivationPreviewAdmission = ActivationPreviewAdmission
  { previewOriginalContextDigest :: String
  , previewBudget :: Word64
  , previewTemplateSha256 :: String
  , previewInputSignature :: CheckedSignature
  , previewInputWitness :: BS.ByteString
  , previewOriginalInterfaces :: [CheckedTemplateInterface]
  , previewOrigin :: !PreviewOrigin
  } deriving (Eq, Show)

-- Only a World can issue a private driver. Its source domain can narrow
-- prepared-body lookup, never extend the captured interface or native graph.
data PreviewOrigin
  = IndependentPreview (String,String)
  | WorldPreview !BS.ByteString ActivationPreviewTarget
  deriving (Eq, Show)

previewOriginalTarget :: ActivationPreviewAdmission -> ActivationPreviewTarget
previewOriginalTarget admission = case previewOrigin admission of
  IndependentPreview owner -> InterfacePreviewTarget owner
  WorldPreview _ target -> target

scopePreviewSourceDomain :: ExactScope -> Maybe BS.ByteString
scopePreviewSourceDomain scope = case previewOrigin <$> scopeActivationPreview scope of
  Just (WorldPreview domain _) -> Just domain
  _ -> Nothing

scopeActivationPreview :: ExactScope -> Maybe ActivationPreviewAdmission
scopeActivationPreview scope = case scopePurpose scope of
  ExactActivationPreviewPurpose admission _ -> Just admission
  _ -> Nothing

scopeIncludePaths :: ExactScope -> Maybe [FilePath]
scopeIncludePaths scope = case scopePurpose scope of
  NoCheckedPurpose -> Nothing
  ExactInspectionPurpose _ paths -> Just paths
  ExactReloadInspectionPurpose _ paths -> Just paths
  ExactActivationPreviewPurpose _ paths -> Just paths

-- Canonical proof belongs to its exact interface row. Core is a separate
-- compiler-input capability, never an imported declaration or native grant.
data CanonicalCoreArtifact = CanonicalCoreArtifact FilePath String deriving (Eq, Show)

canonicalCorePath :: CanonicalCoreArtifact -> FilePath
canonicalCorePath (CanonicalCoreArtifact path _) = path

canonicalCoreSha256 :: CanonicalCoreArtifact -> String
canonicalCoreSha256 (CanonicalCoreArtifact _ sha) = sha

type CanonicalSourceImport = (DependencyQualifier,String,Bool,Maybe String)

data CanonicalOrigin = SourceOriginal [CanonicalSourceImport] | NativeAuthoredDeclaration Generation
  deriving (Eq, Show)

isSourceOriginal :: CanonicalOrigin -> Bool
isSourceOriginal (SourceOriginal _) = True
isSourceOriginal _ = False

data CanonicalInterfaceRole = SourceOriginalRole | NativeDeclarationRole
  deriving (Eq, Show)

-- Candidate promotion validates a carrier without granting a scope role.
data CanonicalInterfacePurpose = ScopeInterface CanonicalInterfaceRole | CandidateCarrier
  deriving (Eq, Show)

originRole :: CanonicalOrigin -> CanonicalInterfaceRole
originRole (SourceOriginal _) = SourceOriginalRole
originRole (NativeAuthoredDeclaration _) = NativeDeclarationRole

data CanonicalInterfaceDescriptor = CanonicalInterfaceDescriptor
  { descriptorCertificatePath :: FilePath
  , descriptorCertificateSha256 :: String
  , descriptorCore :: Maybe CanonicalCoreArtifact
  , descriptorPurpose :: CanonicalInterfacePurpose
  } deriving (Eq, Show)

data CanonicalInterfaceProof = CanonicalInterfaceProof
  { proofCertificatePath :: FilePath
  , proofCertificateSha256 :: String
  , proofCoreArtifact :: Maybe CanonicalCoreArtifact
  , proofInterfaceInput :: InterfaceRow
  , proofNativeInput :: Maybe (FilePath,String)
  , proofExecutionGraphs :: [ExecutionSourceGraph]
  , proofInputCustody :: !CanonicalInputCustody
  , canonicalFacts :: CanonicalModuleCertificate
  }

-- Opaque terminal evidence issued alongside files by their materialization
-- owner. Paths and expected bytes come from that same writer; callers cannot
-- silently reconstruct a fresh-output set from the final scope inventory.
data FreshOutputSeals = FreshOutputSeals !Int !Integer [(FilePath,BS.ByteString,OutputLocation)]

-- The held relation discharges the product paths but still consumes the
-- logical publication budget, including when the module pack is appended.
chargeHeldProducts :: PackageRelation -> FreshOutputSeals -> Either String FreshOutputSeals
chargeHeldProducts relation = appendFreshOutputSeals
  (FreshOutputSeals (packageProductCount relation) (packageProductBytes relation) [])

data OutputLocation = Physical !Int | ReceiverHeld !Int deriving Eq

outputLength :: OutputLocation -> Int
outputLength (Physical size) = size
outputLength (ReceiverHeld size) = size

-- Bound distinct filesystem entries and therefore validation I/O at final
-- publication. Each original may issue several payloads and a certificate;
-- this output-work budget applies to the combined set of distinct paths.
maxFreshOutputEntries :: Int
maxFreshOutputEntries = 16384

-- Match the default request-capture guard. More specific producers impose
-- tighter per-kind and aggregate limits before issuing these terminal seals.
maxFreshOutputBytes :: Integer
maxFreshOutputBytes = 4 * 1024 * 1024 * 1024

emptyFreshOutputSeals :: FreshOutputSeals
emptyFreshOutputSeals = FreshOutputSeals 0 0 []

freshOutputSealFacts :: FreshOutputSeals -> [(FilePath,(BS.ByteString,Maybe Word64))]
freshOutputSealFacts (FreshOutputSeals _ _ outputs) =
  [(path,(sha,heldSize location)) | (path,sha,location) <- outputs]
  where
    heldSize (Physical _) = Nothing
    heldSize (ReceiverHeld size) = Just (fromIntegral size)

-- An immutable capture already owns its digest. Raw outputs are hashed only
-- after the set passes the same path, size and byte-equality checks.
freshOutputSealsFromWrites
  :: [(FilePath,BS.ByteString)] -> [(FilePath,DeliveredArtifact)] -> Either String FreshOutputSeals
freshOutputSealsFromWrites raw captured
  | any (not . allEqual) (Map.elems grouped) =
      Left "fresh output writer issued conflicting bytes for one path"
  | length unique > maxFreshOutputEntries = Left "fresh output inventory exceeds its entry bound"
  | totalBytes > maxFreshOutputBytes = Left "fresh output inventory exceeds its byte bound"
  | any (\(_, (bytes,_,_)) -> BS.null bytes) unique = Left "fresh output inventory contains an empty artifact"
  | otherwise = Right (FreshOutputSeals 0 0 [(path,sha,location) | (path,(_,sha,location)) <- unique])
  where
    grouped = Map.fromListWith (++)
      ([(path,[(bytes,SHA.hash bytes,Physical (BS.length bytes))]) | (path,bytes) <- raw]
      ++ [(path,[(bytes,artifactDigestBytes body,location)]) | (path,delivery) <- captured
         , let body = deliveredBody delivery
               bytes = artifactBytes body
               location = (if deliveredByHost delivery then ReceiverHeld else Physical) (BS.length bytes)])
    allEqual [] = True
    allEqual ((bytes,_,at):rest) = all (\(other,_,there) -> there == at && other == bytes) rest
    unique = Map.toAscList (Map.mapMaybe first grouped)
    first [] = Nothing
    first (bytes:_) = Just bytes
    totalBytes = sum [toInteger (outputLength location) | (_,(_,_,location)) <- unique]

appendOfferedPackageInterfaces :: [(FilePath,OfferedPackageInterface)] -> FreshOutputSeals
  -> Either String FreshOutputSeals
appendOfferedPackageInterfaces [] = Right
appendOfferedPackageInterfaces interfaces = appendFreshOutputSeals (FreshOutputSeals 0 0
  [(path,sha,ReceiverHeld size) | (path,proof) <- interfaces, let (sha,size) = offeredPackageSeal proof])

-- The writer issues a physical seal over the chunks it actually wrote. Its
-- caller has already budgeted the complete format, including framing.
writeFreshOutputStream :: FilePath -> Integer -> BL.ByteString -> IO (FreshOutputSeals,BS.ByteString)
writeFreshOutputStream path expected bytes = do
  unless (expected > 0 && expected <= maxFreshOutputBytes) $
    fail ("fresh output size " ++ show expected ++ " outside 1.." ++ show maxFreshOutputBytes)
  (written,context) <- withBinaryFile path WriteMode $ \handle ->
    foldM (\(previous,context) chunk -> do
      let next = previous + toInteger (BS.length chunk)
      when (next > expected) (fail "fresh output stream exceeded its measured framing")
      BS.hPut handle chunk
      updated <- evaluate (SHA.update context chunk)
      pure (next,updated)) (0,SHA.init) (BL.toChunks bytes)
  unless (written == expected) (fail "fresh output stream differed from its measured framing")
  seal <- evaluate (SHA.finalize context)
  pure (FreshOutputSeals 0 0 [(path,seal,Physical (fromInteger written))],seal)

appendFreshOutputSeals :: FreshOutputSeals -> FreshOutputSeals -> Either String FreshOutputSeals
appendFreshOutputSeals (FreshOutputSeals n a left) (FreshOutputSeals m b right)
  | conflicts = Left "fresh output seals conflict for one path"
  | n + m + length joined > maxFreshOutputEntries = Left "fresh output inventory exceeds its entry bound"
  | a + b + totalBytes > maxFreshOutputBytes = Left "fresh output inventory exceeds its byte bound"
  | otherwise = Right (FreshOutputSeals (n+m) (a+b) joined)
  where
    grouped = Map.fromListWith (++) [(path,[(sha,bound)]) | (path,sha,bound) <- left ++ right]
    consistent [] = Nothing
    consistent (first:rest)
      | all (== first) rest = Just first
      | otherwise = Nothing
    joined = [(path,sha,bound) | (path,records) <- Map.toAscList grouped
      , Just (sha,bound) <- [consistent records]]
    conflicts = any (isNothing . consistent) (Map.elems grouped)
    totalBytes = sum [toInteger (outputLength location) | (_,_,location) <- joined]

-- Metadata validation grants no executable bytes. Promotion and exact-scope
-- admission bind a proof to the single budgeted request input owner.
data CanonicalInputCustody = DescriptorInputs | CapturedCanonicalInputs !(Map.Map FilePath ArtifactBytes)

-- Encoded Core is excluded from proof comparisons: its artifact digest already
-- certifies equality. Comparing the retained payload would turn every scope
-- comparison into another full byte traversal.
instance Eq CanonicalInterfaceProof where
  a == b = proofCertificatePath a == proofCertificatePath b
    && proofCoreArtifact a == proofCoreArtifact b
    && sameCanonicalCertificate a b

instance Show CanonicalInterfaceProof where
  show proof = "CanonicalInterfaceProof " ++ show
    (proofCertificatePath proof,proofCertificateSha256 proof,proofCoreArtifact proof,canonicalFacts proof)

canonicalCertificatePath :: CanonicalInterfaceProof -> FilePath
canonicalCertificatePath = proofCertificatePath

canonicalCertificateSha256 :: CanonicalInterfaceProof -> String
canonicalCertificateSha256 = proofCertificateSha256

-- Every field has a unique canonical encoding. Custody paths can change
-- when a successor stage takes ownership of the same certificate.
sameCanonicalCertificate :: CanonicalInterfaceProof -> CanonicalInterfaceProof -> Bool
sameCanonicalCertificate a b = canonicalCertificateSha256 a == canonicalCertificateSha256 b
  && canonicalFacts a == canonicalFacts b

canonicalCoreArtifact :: CanonicalInterfaceProof -> Maybe CanonicalCoreArtifact
canonicalCoreArtifact = proofCoreArtifact

canonicalInterfaceInput :: CanonicalInterfaceProof -> (ExactIfaceArtifact,FilePath,String)
canonicalInterfaceInput = proofInterfaceInput

canonicalHomeUnits :: CanonicalInterfaceProof -> Set.Set String
canonicalHomeUnits = certificateHomeUnits . canonicalFacts

canonicalSourceSha256 :: CanonicalInterfaceProof -> String
canonicalSourceSha256 = certificateSource . canonicalFacts

canonicalProofMatchesOwner :: String -> (String, String) -> CanonicalInterfaceProof -> Bool
canonicalProofMatchesOwner producer owner proof =
  certificateProducer (canonicalFacts proof) == producer
    && certificateOwner (canonicalFacts proof) == owner

canonicalRequirements :: CanonicalInterfaceProof -> Map.Map (String,String) String
canonicalRequirements = certificateRequirements . canonicalFacts

canonicalOrigin :: CanonicalInterfaceProof -> CanonicalOrigin
canonicalOrigin = certificateOrigin . canonicalFacts

canonicalSourceImports :: CanonicalInterfaceProof -> Maybe [CanonicalSourceImport]
canonicalSourceImports proof = case canonicalOrigin proof of
  SourceOriginal imports -> Just imports
  _ -> Nothing

data ExactInterfaceEvidence
  = ModuleInterfaceEvidence !CanonicalInterfaceProof
  | LocalNativeDeclarationEvidence LocalNativeDeclarationAdmission
  | LexicalJoinEvidence
  | CheckedValueEvidence
  deriving (Eq, Show)

-- Completed module identity excludes custody locations, including relocated
-- certificate/Core files. Complete certificate facts contain no such paths.
normalizeInterfaceEvidence :: ExactInterfaceEvidence -> ExactInterfaceEvidence
normalizeInterfaceEvidence (ModuleInterfaceEvidence proof) = ModuleInterfaceEvidence (proof
  { proofCertificatePath="", proofInputCustody=DescriptorInputs
  , proofCoreArtifact=(\(CanonicalCoreArtifact _ sha) -> CanonicalCoreArtifact "" sha) <$> proofCoreArtifact proof })
normalizeInterfaceEvidence evidence = evidence

type InterfaceRow = (ExactIfaceArtifact,FilePath,String)
type InterfaceOwner = (String,String)

-- Rows and their admitted role have one owner. The ordered index preserves
-- transport order; package facts are issued once from their sealed sidecars.
data ScopeInterfaceInput = ScopeInterfaceInput InterfaceRow !ExactInterfaceEvidence
  deriving (Eq, Show)
-- Physical coverage constrains extension, independently of which groups
-- the issuer grants to an execution. No number of fragments proves completeness.
data NativeCoverage
  = CompleteNative
  | NativeFragments !(Map.Map Word32 [SymbolIdentity]) !(Set.Set SymbolIdentity)
  deriving (Eq, Show)

nativeFragments :: [(Word32,[SymbolIdentity])] -> Either String NativeCoverage
nativeFragments groups = do
  let ordinals = Map.fromList groups
      binders = concatMap snd groups
      identities = Set.fromList binders
  unless (Map.size ordinals == length groups && all (not . null . snd) groups)
    (Left "duplicate or empty native fragment")
  unless (Set.size identities == length binders) (Left "duplicate native fragment binder")
  pure (NativeFragments ordinals identities)

extendNativeCoverage :: NativeCoverage -> NativeCoverage -> Either String NativeCoverage
extendNativeCoverage (NativeFragments present inherited) (NativeFragments incoming fresh)
  | not (Map.null incoming) && Map.disjoint present incoming && Set.disjoint inherited fresh =
      Right (NativeFragments (Map.union present incoming) (Set.union inherited fresh))
  | otherwise = Left "empty or overlapping native fragment extension"
extendNativeCoverage _ _ = Left "cannot extend or replace complete native coverage"

nativeFragmentGroups :: NativeCoverage -> Maybe (Map.Map Word32 [SymbolIdentity])
nativeFragmentGroups CompleteNative = Nothing
nativeFragmentGroups (NativeFragments groups _) = Just groups

nativeCoverageContains :: NativeCoverage -> SymbolIdentity -> Bool
nativeCoverageContains CompleteNative _ = True
nativeCoverageContains (NativeFragments _ binders) binder = Set.member binder binders

-- Availability is the immutable grant on a physical carrier. It adds no
-- selected executable roots to the scope.
data NativeAvailability = FullCarrier | IssuedGroups [ExactOriginalGroup]
  deriving (Eq, Show)
newtype NativeArtifact = NativeArtifact BS.ByteString deriving (Eq, Ord, Show)

data AdmittedOriginalCensus = AdmittedOriginalCensus
  { admittedArtifact :: !NativeArtifact
  , admittedProduct :: !ExactProduct
  , admittedCensus :: !OriginalNativeCensus
  , admittedCoverage :: !NativeCoverage
  , admittedAvailability :: !NativeAvailability
  } deriving (Eq, Show)

-- Rust projects this association from its issued group authority. The receiving
-- scope checks its exact correspondence to authenticated census observations.
data NativeOriginalResolution = NativeOriginalResolution
  { resolutionSource :: !(NativeArtifact,String,String,String,Word,Word)
  , resolutionImport :: !Native.NativeImportObservation
  , resolutionBinder :: !SymbolIdentity
  , resolutionTarget :: !(String,String,String,Word)
  } deriving (Eq, Show)
data AdmittedScopeInputs = AdmittedScopeInputs [InterfaceOwner]
  (Map.Map InterfaceOwner ScopeInterfaceInput) AdmittedPackageImports
  (Map.Map InterfaceOwner AdmittedOriginalCensus) (Maybe CapturedScopeInputs) deriving Show

data CapturedScopeInputs = CapturedScopeInputs RequestOriginalInputs RequestIfaceDecoder deriving Show

-- One compiler universe retains immutable original content independently of
-- completed environment variants. Each physical invocation still issues its
-- own exact selection, allowance, paths and publication obligations.
data ExactInputOwner = ExactInputOwner Integer (MVar RetainedOriginalInputs)
data RetainedOriginalInputs = RetainedOriginalInputs
  !OriginalImages RequestIfaceDecoder DecodedOriginalFacts !WorldReservation !RowEntries

-- Keep the ordered image selection and its content projection together.
-- The byte count excludes bytes already charged to the World reservation.
data OriginalImages = OriginalImages ![(String,CapturedOriginalContent)] !CapturedOriginalContent !Integer

-- The exact input owner borrows the immutable index already charged to
-- Worlds. It never acquires their source, binding or scratch authority.
data WorldReservation = WorldReservation !Integer !RetainedBodies

-- An admission shares physical decodes across independently selected TYPE
-- closures. The custody and semantic rows still come from each demand.
data WorldInputReader = WorldInputReader !(MVar RetainedOriginalInputs) !PackageRootSource !RequestIfaceDecoder

newWorldInputReader :: ExactInputOwner -> IO WorldInputReader
newWorldInputReader = newWorldInputReaderUsing observationPackageSource

newWorldInputReaderUsing :: PackageRootSource -> ExactInputOwner -> IO WorldInputReader
newWorldInputReaderUsing source (ExactInputOwner _ state) = do
  RetainedOriginalInputs _ decoder _ _ _ <- readMVar state
  WorldInputReader state source <$> newAdmissionIfaceDecoder decoder

-- A held primary selection keeps only raw ModIface decodes of interfaces
-- already charged to that World. The original-image decoder below it has a
-- separate seal policy. Each admission still gets its own transient layer
-- for operands and visible values, and rechecks custody and package proofs.
newtype WorldPrimaryDecoder = WorldPrimaryDecoder WorldInputReader

newWorldPrimaryDecoder :: ExactInputOwner -> WorldInputFacts -> IO (Maybe WorldPrimaryDecoder)
newWorldPrimaryDecoder _ facts | worldInputsPrimaryIsEmpty facts = pure Nothing
newWorldPrimaryDecoder owner facts = do
  reader <- newWorldInputReader owner
  let seals = Set.fromList [exactSha256 artifact
        | association <- Map.elems (worldSelectedPrimary facts)
        , let ScopeInterfaceInput (artifact,_,_) _ = worldPrimaryRow association]
  _ <- pruneRequestIfaceDecoder seals (worldIfaceDecoder reader)
  pure (Just (WorldPrimaryDecoder reader))

newWorldAdmissionReader :: PackageRootSource -> ExactInputOwner -> Maybe WorldPrimaryDecoder -> IO WorldInputReader
newWorldAdmissionReader source owner@(ExactInputOwner _ state) retained = case retained of
  Just (WorldPrimaryDecoder (WorldInputReader prior _ decoder)) | state == prior ->
    WorldInputReader state source <$> newAdmissionIfaceDecoder decoder
  _ -> newWorldInputReaderUsing source owner

worldIfaceDecoder :: WorldInputReader -> RequestIfaceDecoder
worldIfaceDecoder (WorldInputReader _ _ decoder) = decoder

newExactInputOwner :: IO ExactInputOwner
newExactInputOwner = do
  allowance <- requestCaptureByteLimit
  configured <- lookupEnv "TIDEPOOL_RETAINED_ORIGINAL_INPUT_BYTES"
  retention <- case configured of
    Nothing -> pure (128 * 1024 * 1024)
    Just value -> case readMaybe value of
      Just amount | amount >= 0 -> pure amount
      _ -> fail "TIDEPOOL_RETAINED_ORIGINAL_INPUT_BYTES must be a nonnegative integer"
  decoder <- newRequestIfaceDecoder
  -- Inactive acceleration is deliberately smaller than a request allowance.
  -- RSS admission/rotation continues to own total GHC residency.
  let limit = min allowance retention
  ExactInputOwner limit <$> newMVar (RetainedOriginalInputs (OriginalImages [] emptyCapturedOriginalContent 0) decoder emptyDecodedOriginalFacts (WorldReservation 0 emptyRetainedBodies)
    (RowEntries limit 0 0 Map.empty Map.empty (HeldEncodings Nothing Nothing Nothing Nothing)))

-- The input owner retains row bytes only in the space left by World backing
-- and original images. Row donors own no compiler objects.
type RowOwner = (T.Text,T.Text)
data HeldRow = HeldRow !ModuleProductDonor !Integer
data RowEntries = RowEntries !Integer !Integer !Integer !(Map.Map RowOwner HeldRow) !(Map.Map Integer RowOwner)
  !HeldEncodings

-- Cache only the encoded support table. Its rows have already passed
-- closure checks. Physical products and compiler admission stay independent.
type SupportEncodingKey =
  [((T.Text,T.Text,T.Text,T.Text,[(T.Text,T.Text,T.Text)]),
    [(Word,[Schema.GlobalWitnessFor WorldOriginalReference],Maybe BS.ByteString)])]
data HeldEncoding key body = HeldEncoding !key !body !Integer
data HeldEncodings = HeldEncodings
  { heldSupport :: !(Maybe (HeldEncoding SupportEncodingKey ArtifactBytes))
  , heldPackage :: !(Maybe (HeldEncoding PackageRelationKey PackageRelation))
  , heldDependencies :: !(Maybe (HeldEncoding WorldDependencyKey ArtifactBytes))
  , heldSelection :: !(Maybe (HeldEncoding WorldDependencyKey ArtifactBytes))
  }

-- Charge every occurrence including repeated references, list cells, boxed
-- coordinates and up to four UTF-8 bytes per character. Traversing each field
-- here also detaches lazy projections from the compiler environment.
supportCharge :: SupportEncodingKey -> ArtifactBytes -> Maybe Integer
supportCharge modules body = do
  keyBytes <- foldM chargeModule 2048 modules
  pure (keyBytes + toInteger (BS.length (artifactBytes body)))
  where
    text value = 64 + 4 * toInteger (T.length value)
    chargeModule total ((unit,name,source,iface,requirements),groups) =
      let cost = foldl' (\n (u,m,s) -> n + 96 + text u + text m + text s)
            (total + 160 + text unit + text name + text source + text iface) requirements
      in cost `seq` foldM chargeGroup cost groups
    chargeGroup total (ordinal,globals,metadata) =
      let cost = total + 160 + maybe 0 (toInteger . BS.length) metadata
      in ordinal `seq` cost `seq` foldM chargeWitness cost globals
    chargeWitness total (Schema.NativeInputRow (SymbolIdentity u m ns ident parent) rep signature evaluated owner) = do
      edge <- case owner of
        Schema.SourceOwner unit name Nothing ordinal -> ordinal `seq` Just (text unit + text name)
        Schema.PackageOwner unit name seal -> Just (text unit + text name + text seal)
        _ -> Nothing
      let cost = total + 256 + text u + text m + text ns + text ident + maybe 0 text parent
            + edge + chargeRep rep + maybe 0 chargeSignature signature
      evaluated `seq` cost `seq` Just cost
    chargeSignature (Schema.Signature args result) = 96 + reps args + case result of
      Schema.Returns results -> reps results
      _ -> 0
    reps = foldl' (\n rep -> n + chargeRep rep) 0
    chargeRep rep = case rep of
      Schema.IntRep width -> width `seq` 64
      Schema.WordRep width -> width `seq` 64
      Schema.FloatRep width -> width `seq` 64
      _ -> 64

reuseSupportEncoding :: Maybe ExactInputOwner -> SupportEncodingKey -> ArtifactBytes
  -> IO (Bool,ArtifactBytes)
reuseSupportEncoding = reuseEncoding heldSupport
  (\entry held -> held {heldSupport=Just entry}) supportCharge

acquireWorldPackageRelation :: Maybe ExactInputOwner -> PackageInputs -> IO (Bool,PackageRelation)
acquireWorldPackageRelation owner groups = reuseEncodingWith heldPackage
  (\entry held -> held {heldPackage=Just entry}) (\query value -> Just (packageRelationCharge query value))
  owner key (either fail pure . build)
  where (key,build) = packageRelationProbe groups

dependencyCharge :: WorldDependencyKey -> ArtifactBytes -> Maybe Integer
dependencyCharge key body = Just (worldDependencyKeyCharge key + toInteger (BS.length (artifactBytes body)))

reuseWorldDependencyEncoding :: Maybe ExactInputOwner -> WorldDependencyKey -> ArtifactBytes
  -> IO (Bool,ArtifactBytes)
reuseWorldDependencyEncoding = reuseEncoding heldDependencies
  (\entry held -> held {heldDependencies=Just entry}) dependencyCharge

reuseEncoding :: Eq key => (HeldEncodings -> Maybe (HeldEncoding key body))
  -> (HeldEncoding key body -> HeldEncodings -> HeldEncodings) -> (key -> body -> Maybe Integer)
  -> Maybe ExactInputOwner -> key -> body -> IO (Bool,body)
reuseEncoding lookupEntry insertEntry entryCharge owner key fresh =
  reuseEncodingWith lookupEntry insertEntry entryCharge owner key (const (pure (False,fresh)))

reuseEncodingWith :: Eq key => (HeldEncodings -> Maybe (HeldEncoding key body))
  -> (HeldEncoding key body -> HeldEncodings -> HeldEncodings) -> (key -> body -> Maybe Integer)
  -> Maybe ExactInputOwner -> key -> (Maybe body -> IO (Bool,body)) -> IO (Bool,body)
reuseEncodingWith _ _ _ Nothing _ build = build Nothing
reuseEncodingWith lookupEntry insertEntry entryCharge (Just (ExactInputOwner _ ref)) key build = do
  RetainedOriginalInputs _ _ _ _ (RowEntries _ _ _ _ _ held) <- readMVar ref
  case lookupEntry held of
    Just (HeldEncoding previous body _) | key == previous -> pure (True,body)
    prior -> do
      -- Never evaluate a new encoding or traverse a key under the owner lock.
      (hit,fresh) <- build (fmap (\(HeldEncoding _ v _) -> v) prior)
      forM_ (entryCharge key fresh) $ \cost -> do
        charge <- evaluate cost
        modifyMVarMasked ref $ \current@(RetainedOriginalInputs images decoder facts world
            (RowEntries allowance used next rows fifo old)) -> do
          let rowBytes = used - maybe 0 (\(HeldEncoding _ _ size) -> size) (lookupEntry old)
          if rowBytes + charge > allowance then pure (current,()) else do
            let updated = RowEntries allowance (rowBytes + charge) next rows fifo
                  (insertEntry (HeldEncoding key fresh charge) old)
            inputs <- evaluate (RetainedOriginalInputs images decoder facts world updated)
            pure (inputs,())
      pure (hit,fresh)

moduleRowRetention :: ExactInputOwner -> IO (Int,Integer,Integer)
moduleRowRetention (ExactInputOwner _ ref) = do
  RetainedOriginalInputs _ _ _ _ (RowEntries available used _ rows _ _) <- readMVar ref
  pure (Map.size rows,used,available)

lookupModuleRowDonor :: ExactInputOwner -> RowOwner -> IO (Maybe ModuleProductDonor)
lookupModuleRowDonor (ExactInputOwner _ ref) owner = do
  RetainedOriginalInputs _ _ _ _ (RowEntries _ _ _ rows _ _) <- readMVar ref
  pure $ case Map.lookup owner rows of
    Just (HeldRow donor _) -> Just donor
    Nothing -> Nothing

removeRow :: RowOwner -> RowEntries -> RowEntries
removeRow owner entries@(RowEntries allowance used next rows fifo held) = case Map.lookup owner rows of
  Nothing -> entries
  Just (HeldRow donor age) -> RowEntries allowance (used - moduleProductDonorCharge donor) next
    (Map.delete owner rows) (Map.delete age fifo) held

trimRows :: Integer -> RowEntries -> RowEntries
trimRows allowance entries@(RowEntries _ used next rows fifo held)
  | used > allowance, Just (HeldEncoding _ _ charge) <- heldPackage held =
      trimRows allowance (RowEntries allowance (used - charge) next rows fifo (held {heldPackage=Nothing}))
  | used > allowance, Just (HeldEncoding _ _ charge) <- heldSelection held =
      trimRows allowance (RowEntries allowance (used - charge) next rows fifo (held {heldSelection=Nothing}))
  | used > allowance, Just (HeldEncoding _ _ charge) <- heldDependencies held =
      trimRows allowance (RowEntries allowance (used - charge) next rows fifo (held {heldDependencies=Nothing}))
  | used > allowance, Just (HeldEncoding _ _ charge) <- heldSupport held =
      trimRows allowance (RowEntries allowance (used - charge) next rows fifo (held {heldSupport=Nothing}))
  | used > allowance, Just (_,oldest) <- Map.lookupMin fifo = trimRows allowance (removeRow oldest entries)
  | otherwise = RowEntries allowance used next rows fifo held

publishModuleRowDonor :: ExactInputOwner -> ModuleProductDonor -> IO ()
publishModuleRowDonor (ExactInputOwner _ ref) donor = modifyMVarMasked ref $
  \previous@(RetainedOriginalInputs images decoder facts world entries@(RowEntries allowance _ _ _ _ _)) ->
    if charge > allowance then pure (previous,()) else do
      let RowEntries _ used next rows fifo held = trimRows (allowance-charge) (removeRow owner entries)
          updated = RowEntries allowance (used+charge) (next+1)
            (Map.insert owner (HeldRow donor next) rows) (Map.insert next owner fifo) held
      nextInputs <- evaluate (RetainedOriginalInputs images decoder facts world updated)
      pure (nextInputs,())
  where
    owner = moduleProductDonorOwner donor
    charge = moduleProductDonorCharge donor

-- Original bytes and optional world backing consume this one byte allowance.
-- The count limit belongs only to original images, never World graph entries.
-- CompilerUniverse publishes the World charge together with its body index.
data InputRetentionLimits = InputRetentionLimits
  { optionalInputByteLimit :: !Integer
  , originalImageCountLimit :: !Int
  }

exactInputRetentionLimits :: ExactInputOwner -> InputRetentionLimits
exactInputRetentionLimits (ExactInputOwner limit _) = InputRetentionLimits limit maxRetainedOriginalImages

-- Bound optional original-image metadata in its original unit. World and
-- backing-node counts are observations, not claims on these image slots.
maxRetainedOriginalImages :: Int
maxRetainedOriginalImages = 4096

selectRetainedOriginalInputs :: Integer -> WorldReservation
  -> [(String,CapturedOriginalContent)] -> OriginalImages
selectRetainedOriginalInputs limit (WorldReservation worldBytes bodies) =
  keep maxRetainedOriginalImages [] emptyCapturedOriginalContent 0
  where
    keep 0 kept content used _ = OriginalImages (reverse kept) content used
    keep _ kept content used [] = OriginalImages (reverse kept) content used
    keep remaining kept content used (entry@(_,more):rest)
      | worldBytes + next <= limit = keep (remaining-1) (entry:kept) combined next rest
      | otherwise = keep remaining kept content used rest
      where
        (combined,cost) = extendOriginalContent bodies content more
        next = used + cost

-- The sole world consumer preforces its successor before entering this masked
-- commit. Publication performs only nonblocking owner writes after decoder
-- pruning, just like exact-scope raw/decoder publication below.
commitWorldInputRetention :: ExactInputOwner -> WorldPayloads -> Integer -> IO () -> IO ()
commitWorldInputRetention (ExactInputOwner limit state) (WorldPayloads _ bodies) worldBytes publish =
  modifyMVarMasked state $ \(RetainedOriginalInputs (OriginalImages retained _ _) decoder
      (DecodedOriginalFacts certificates packages native graphs) _ donors) -> do
    unless (worldBytes >= retainedBodyBytes bodies && worldBytes <= limit)
      (fail "optional world retention exceeds the shared input allowance")
    let reservation = WorldReservation worldBytes bodies
        settled@(OriginalImages images content extra) = selectRetainedOriginalInputs limit reservation retained
        seals = Set.map fst (capturedOriginalContentKeys content)
        certificateFacts = Map.restrictKeys certificates seals
        packageFacts = Map.filterWithKey (\(sha,_,_,_) _ -> sha `Set.member` seals) packages
        nativeFacts = Map.restrictKeys native seals
        graphFacts = Map.restrictKeys graphs seals
        next = RetainedOriginalInputs settled decoder
          (DecodedOriginalFacts certificateFacts packageFacts nativeFacts graphFacts) reservation
          (trimRows (limit - worldBytes - extra) donors)
    _ <- evaluate (length images + Set.size seals + Map.size certificateFacts
      + Map.size packageFacts + Map.size nativeFacts + Map.size graphFacts)
    _ <- evaluate next
    ready <- evaluate (next,())
    _ <- pruneRequestIfaceDecoder seals decoder
    publish
    pure ready

data DecodedOriginalFacts = DecodedOriginalFacts
  (Map.Map String CanonicalModuleCertificate)
  (Map.Map (String,String,String,String) PackageImportEvidence)
  (Map.Map String OriginalNativeCensus)
  (Map.Map String ExecutionSourceGraph)

emptyDecodedOriginalFacts :: DecodedOriginalFacts
emptyDecodedOriginalFacts = DecodedOriginalFacts Map.empty Map.empty Map.empty Map.empty

memoOriginalFact :: Ord key => IORef (Map.Map String Integer) -> Bool -> String -> IORef (Map.Map key value)
  -> key -> IO value -> IO value
memoOriginalFact counts timing label state key acquire = do
  let counted suffix = do
        let metric = label ++ suffix
        modifyIORef' counts (Map.adjust (+ 1) metric)
        emitCount timing metric 1
  facts <- readIORef state
  case Map.lookup key facts of
    Just fact -> counted ".hits" >> pure fact
    Nothing -> do
      fact <- acquire
      modifyIORef' state (Map.insert key fact)
      counted ".misses"
      pure fact


instance Eq AdmittedScopeInputs where
  AdmittedScopeInputs orderA inputsA rootsA censusA _ == AdmittedScopeInputs orderB inputsB rootsB censusB _ =
    orderA == orderB && inputsA == inputsB && rootsA == rootsB && censusA == censusB

scopeCapturedInputs :: ExactScope -> Maybe RequestOriginalInputs
scopeCapturedInputs scope = let AdmittedScopeInputs _ _ _ _ custody = scopeInputs scope
  in (\(CapturedScopeInputs inputs _) -> inputs) <$> custody

scopeIfaceDecoder :: ExactScope -> IO RequestIfaceDecoder
scopeIfaceDecoder scope = let AdmittedScopeInputs _ _ _ _ custody = scopeInputs scope
  in maybe (fail "exact scope decoder custody is not sealed") (\(CapturedScopeInputs _ decoder) -> pure decoder) custody

retainCapturedInputs :: RequestOriginalInputs -> ExactScope -> IO ExactScope
retainCapturedInputs custody scope = do
  let AdmittedScopeInputs _ _ _ _ previous = scopeInputs scope
  decoder <- maybe newRequestIfaceDecoder (\(CapturedScopeInputs _ retained) -> pure retained) previous
  pure (retainCapturedInputsUsing custody decoder scope)

retainCapturedInputsUsing :: RequestOriginalInputs -> RequestIfaceDecoder -> ExactScope -> ExactScope
retainCapturedInputsUsing custody decoder scope =
  let AdmittedScopeInputs order inputs roots census _ = scopeInputs scope
  in scope {scopeInputs=AdmittedScopeInputs order (bindCapturedProofs custody inputs) roots census (Just (CapturedScopeInputs custody decoder))}

bindCapturedProofs :: RequestOriginalInputs -> Map.Map InterfaceOwner ScopeInterfaceInput
  -> Map.Map InterfaceOwner ScopeInterfaceInput
bindCapturedProofs custody = Map.map bind
  where
    available = requestInputBodies custody
    bind (ScopeInterfaceInput row (ModuleInterfaceEvidence proof)) =
      ScopeInterfaceInput row (ModuleInterfaceEvidence (bindCanonicalBodies available proof))
    bind input = input

-- Each semantic admission retains only its own selected bodies. The receiving
-- request keeps allowance and current selection obligations separately.
bindCanonicalProofInputs :: RequestOriginalInputs -> CanonicalInterfaceProof -> CanonicalInterfaceProof
bindCanonicalProofInputs custody = bindCanonicalBodies (requestInputBodies custody)

bindCanonicalBodies :: Map.Map FilePath ArtifactBytes -> CanonicalInterfaceProof -> CanonicalInterfaceProof
bindCanonicalBodies available proof = proof {proofInputCustody=CapturedCanonicalInputs selected}
  where
    selected = Map.fromList [(path,body) | (path,sha) <- canonicalInputSeals proof
      , Just body <- [Map.lookup path available], artifactSha256 body == sha]

canonicalInputSeals :: CanonicalInterfaceProof -> [(FilePath,String)]
canonicalInputSeals proof =
  let (iface,packages,packageSha) = proofInterfaceInput proof
  in [(exactPath iface,exactSha256 iface),(packages,packageSha)
     ,(canonicalCertificatePath proof,canonicalCertificateSha256 proof)]
     ++ maybe [] (\core -> [(canonicalCorePath core,canonicalCoreSha256 core)]) (canonicalCoreArtifact proof)
     ++ maybe [] pure (proofNativeInput proof)

canonicalBodies :: CanonicalInterfaceProof -> [(FilePath,ArtifactBytes)]
canonicalBodies proof = case proofInputCustody proof of
  CapturedCanonicalInputs bodies -> Map.toAscList bodies
  DescriptorInputs -> []

scopeInterfaces :: ExactScope -> [InterfaceRow]
scopeInterfaces scope = inputRows (scopeInputs scope)

inputRows :: AdmittedScopeInputs -> [InterfaceRow]
inputRows (AdmittedScopeInputs order inputs _ _ _) =
  [row | owner <- order, let ScopeInterfaceInput row _ = inputs Map.! owner]

scopeInterfaceEvidence :: ExactScope -> Map.Map InterfaceOwner ExactInterfaceEvidence
scopeInterfaceEvidence = inputEvidence . scopeInputs

inputEvidence :: AdmittedScopeInputs -> Map.Map InterfaceOwner ExactInterfaceEvidence
inputEvidence (AdmittedScopeInputs _ inputs _ _ _) = Map.map (\(ScopeInterfaceInput _ evidence) -> evidence) inputs

makeScopeInputs :: [InterfaceRow] -> Map.Map InterfaceOwner ExactInterfaceEvidence
  -> AdmittedPackageImports -> AdmittedScopeInputs
makeScopeInputs rows evidence roots = AdmittedScopeInputs (map rowOwner rows)
  (Map.fromList [(rowOwner row,ScopeInterfaceInput row (evidence Map.! rowOwner row)) | row <- rows]) roots Map.empty Nothing

scopeAvailableOriginalProducts :: ExactScope -> [ExactProduct]
scopeAvailableOriginalProducts = map fst . scopeAvailableNativeInputs

scopeAvailableNativeInputs :: ExactScope -> [(ExactProduct,NativeCoverage)]
scopeAvailableNativeInputs scope =
  [(availableNativeProduct (admittedProduct row) (admittedAvailability row),admittedCoverage row)
  | selected <- scopeProducts scope
  , let row = census Map.! (originalUnit selected,originalModule selected)]
  where AdmittedScopeInputs _ _ _ census _ = scopeInputs scope

-- A bounded import can legitimately lack code. Only the exact carrier
-- establishes withholding. An absent binder may need fresh preparation,
-- even when requested alongside a withheld one.
scopeWithheldNativeBinders :: ExactScope -> Native.HomeOwner -> Set.Set SymbolIdentity
scopeWithheldNativeBinders scope carrier@(unit,name,_,_,_) =
  case Map.lookup (unit,name) census of
    Just row | carrier == originalCarrier (admittedProduct row)
             , IssuedGroups issued <- admittedAvailability row ->
      binders (originalGroups (admittedProduct row)) `Set.difference` binders issued
    _ -> Set.empty
  where
    AdmittedScopeInputs _ _ _ census _ = scopeInputs scope
    binders = Set.fromList . concatMap originalBinders

-- Native dependency observations follow admitted availability, independently of
-- selected executable roots. Every product retains its authenticated census.
scopeAvailableNativeGroupObservations :: ExactScope
  -> Either String [(ExactProduct, [NativeGroupObservation])]
scopeAvailableNativeGroupObservations scope = mapM available (scopeProducts scope)
  where
    AdmittedScopeInputs _ _ _ census _ = scopeInputs scope
    available selected = do
      admitted <- maybe
        (Left "admitted scope product lacks its authenticated native census") Right
        (Map.lookup (originalUnit selected, originalModule selected) census)
      (_,groups) <- availableCensusGroups admitted
      pure (availableNativeProduct (admittedProduct admitted) (admittedAvailability admitted), groups)

-- Only versioned dependency edges can name these groups. They do not supply
-- compiler Names, executable roots, or a module in the current namespace.
scopeHistoricalNativeGroups :: ExactScope -> [(Native.HomeOwner, [NativeGroupObservation])]
scopeHistoricalNativeGroups = ownedScopeHistoricalGroups

-- The scope authenticates the destination seals for every available Source
-- occurrence. A candidate or a predecessor may first provide the matching
-- group during stage admission. Retain those facts with the exact scope.
scopeNativeSourceRequirements :: ExactScope -> [(Native.HomeOwner,Word,SymbolIdentity)]
scopeNativeSourceRequirements = nativeSourceRequirements . ownedScopeNativeDependencies

originalCarrier :: ExactProduct -> Native.HomeOwner
originalCarrier product = (originalUnit product,originalModule product,originalVersion product,
  originalIfaceSha256 product,originalProductSha256 product)

-- Several scoped issuances can contribute observations for one physical
-- group. Resolution is checked by source artifact at admission. A consumer
-- must still present the corresponding observed binding and binder.
type NativeObservationKey = (Native.HomeOwner,Word,Word)

data NativeDependencyIndex = NativeDependencyIndex
  { nativeResolutions :: !(Map.Map NativeObservationKey [NativeOriginalResolution])
  , nativeSourceRequirements :: ![(Native.HomeOwner,Word,SymbolIdentity)]
  } deriving (Eq, Show)

data AdmittedNativeUse
  = ResolvedOriginal !NativeObservationKey !NativeOriginalResolution
  | ResolvedSource !Native.HomeOwner !Word !SymbolIdentity

scopeNativeOriginalResolution :: ExactScope -> Native.HomeOwner -> Word -> Word
  -> Native.NativeGlobalObservation -> Either String (String,String,String,Word)
scopeNativeOriginalResolution scope owner ordinal index global = do
  rows <- maybe (Left "native Original resolution is absent") Right
    (Map.lookup (owner,ordinal,index) (nativeResolutions (ownedScopeNativeDependencies scope)))
  case Set.toList (Set.fromList [resolutionTarget row | row <- rows
            , resolutionBinder row == Native.nativeGlobalIdentity global
            , resolutionImport row == Native.nativeGlobalImport global]) of
    [target] -> pure target
    [] -> Left "native Original resolution differs from its exact global observation"
    _ -> Left "ambiguous native Original resolution for a physical global observation"

availableNativeProduct :: ExactProduct -> NativeAvailability -> ExactProduct
availableNativeProduct full FullCarrier = full
availableNativeProduct full (IssuedGroups groups) = full {originalGroups=groups}

validateNativeSelection :: ExactProduct -> ExactProduct -> OriginalNativeCensus -> NativeAvailability -> IO ()
validateNativeSelection selected full census availability = do
  unless (selected {originalGroups=[]} == full {originalGroups=[]})
    (fail "selected native product differs from its admitted full carrier")
  unless (nativeCensusSelectionMatches census (originalGroups selected))
    (fail "selected native groups differ from their authenticated census")
  let available = Set.fromList (map originalOrdinal (originalGroups (availableNativeProduct full availability)))
  unless (Set.fromList (map originalOrdinal (originalGroups selected)) `Set.isSubsetOf` available)
    (fail "selected native groups exceed their issued availability")

newtype NativeOrdinalSelection = NativeOrdinalSelection [Word]

data OfferedNativeAvailability = OfferedFullCarrier | OfferedIssuedGroups NativeOrdinalSelection

type OfferedHistoricalGroups = (Native.HomeOwner, (FilePath,String), NativeOrdinalSelection, NativeArtifact)

data OfferedNativeProduct = OfferedNativeProduct
  !ExactProduct !NativeOrdinalSelection !(FilePath,String) !OfferedNativeAvailability
  !NativeInputClassification !NativeArtifact

admitOriginalCensusUsing :: (FilePath -> String -> IO OriginalNativeCensus) -> String
  -> Map.Map InterfaceOwner ExactInterfaceEvidence -> [OfferedNativeProduct]
  -> IO (Map.Map InterfaceOwner AdmittedOriginalCensus)
admitOriginalCensusUsing readFacts producer evidence offered = Map.fromList <$> forM offered
  (\(OfferedNativeProduct selected _ (path,sha) offeredAvailability _ artifact) -> do
    native <- readFacts path sha
    let key = (originalUnit selected,originalModule selected)
        expectedOwner = (originalUnit selected,originalModule selected,originalVersion selected,
          originalIfaceSha256 selected,originalProductSha256 selected)
    unless (nativeCensusOwner native == expectedOwner)
      (fail ("original native certification differs from its exact carrier: " ++ show key))
    case Map.lookup key evidence of
      Just (ModuleInterfaceEvidence proof)
        | canonicalProofMatchesOwner producer key proof
        , nativeCensusCanonicalCertificate native == Just (canonicalCertificateSha256 proof)
        , nativeCensusRequirements native == canonicalRequirements proof -> pure ()
      _ -> fail ("original native certification differs from its canonical owner: " ++ show key)
    availability <- case offeredAvailability of
      OfferedFullCarrier -> do
        unless (Native.nativeCensusIsComplete native)
          (fail "full availability requires explicitly complete native coverage")
        pure FullCarrier
      OfferedIssuedGroups (NativeOrdinalSelection ordinals) ->
        IssuedGroups <$> either fail pure (selectNativeCensusGroups native ordinals)
    let full = selected {originalGroups=nativeCensusExactGroups native}
    coverage <- if Native.nativeCensusIsComplete native then pure CompleteNative else
      either fail pure (nativeFragments [(fromIntegral (originalOrdinal group),originalBinders group)
        | group <- originalGroups full])
    pure (key,AdmittedOriginalCensus artifact full native coverage availability))

type CensusSelection = (OriginalNativeCensus,[NativeGroupObservation])

admitHistoricalGroups :: (FilePath -> String -> IO OriginalNativeCensus)
  -> Map.Map InterfaceOwner ExactInterfaceEvidence
  -> [OfferedHistoricalGroups] -> IO [(NativeArtifact,CensusSelection)]
admitHistoricalGroups readCensus evidence = mapM admit
  where
    admit (owner@(unit,name,_,iface,_),(path,sha),NativeOrdinalSelection ordinals,artifact) = do
      census <- readCensus path sha
      unless (nativeCensusOwner census == owner) (fail "historical native census differs from its exact carrier")
      canonical <- maybe (fail "historical native census lacks canonical certification") pure
        (nativeCensusCanonicalCertificate census)
      case Map.lookup (unit,name) evidence of
        Just (ModuleInterfaceEvidence proof) | canonicalCertificateSha256 proof == canonical ->
          unless (certificateInterface (canonicalFacts proof) == iface
            && nativeCensusRequirements census == canonicalRequirements proof)
            (fail "historical native census differs from its canonical certification")
        _ -> pure ()
      groups <- either fail pure (selectNativeCensusGroupObservations census ordinals)
      pure (artifact,(census,groups))

availableCensusGroups :: AdmittedOriginalCensus -> Either String CensusSelection
availableCensusGroups admitted = do
  let census = admittedCensus admitted
      availability = admittedAvailability admitted
  groups <- case availability of
    FullCarrier -> Right (nativeCensusGroupObservations census)
    IssuedGroups issued -> selectNativeCensusGroupObservations census (map originalOrdinal issued)
  pure (census,groups)

-- A grant is scoped to an artifact, even when two issuances share physical
-- bytes. Traverse these exact occurrences before projecting global witnesses
-- to physical coordinates for the stage. Neither a matching owner nor a
-- matching version can authorize a withheld group of another issuance.
admitNativeDependencies :: Map.Map InterfaceOwner AdmittedOriginalCensus
  -> [(NativeArtifact,CensusSelection)] -> [NativeOriginalResolution] -> Either String NativeDependencyIndex
admitNativeDependencies direct history offered = do
  current <- forM (Map.elems direct) $ \admitted ->
    (,) (admittedArtifact admitted) <$> availableCensusGroups admitted
  let selections = current ++ history
      physicalKey (unit,name,version,_,_) = (unit,name,version)
      carriers = Map.fromList [(physicalKey carrier,carrier)
        | (_,(census,_)) <- selections, let carrier = nativeCensusOwner census]
      receipts = Map.fromList [(artifact,census) | (artifact,(census,_)) <- selections]
      groupRows inputs = [((artifact,Native.nativeGroupOrdinal group),group)
        | (artifact,(_,groups)) <- inputs, group <- groups]
      directGroups = Map.fromList (groupRows current)
      oldGroups = Map.fromList (groupRows history)
      allGroups = Map.union directGroups oldGroups
      historicalKeys = Map.keysSet oldGroups
      occurrences = Map.fromListWith (++)
        [((nativeCensusOwner census,ordinal),[(artifact,ordinal)])
        | (artifact,(census,groups)) <- selections, group <- groups
        , let ordinal = Native.nativeGroupOrdinal group]
      offeredIndex = Map.fromList [(resolutionSource row,row) | row <- offered]
      requireTarget errorText key binder = do
        unless (maybe False (elem binder . Native.nativeGroupBinders) (Map.lookup key allGroups))
          (Left errorText)
        pure [key | Set.member key historicalKeys]
      sourceTarget source carrier target ordinal binder = do
        let mismatch = "native source dependency lacks its sealed destination group or binder"
            candidates = Map.findWithDefault [] (target,ordinal) occurrences
        key <- case candidates of
          _ | carrier == target -> Right (source,ordinal)
          [destination] -> Right destination
          [] -> Left mismatch
          _ -> Left "native source dependency has ambiguous destination artifacts"
        requireTarget mismatch key binder
      matchGroup fromHistory artifact census group = do
        let carrier@(unit,name,version,_,_) = nativeCensusOwner census
            ordinal = Native.nativeGroupOrdinal group
        edges <- forM (zip [0..] (Native.nativeGroupGlobals group)) $ \(index,global) ->
          case Native.nativeGlobalImport global of
            observation@(Native.NativeOriginalBindingImport _ _ _ (targetArtifact,_)) -> do
              row <- maybe (Left "native Original resolutions differ from available census observations") Right
                (Map.lookup (artifact,unit,name,version,ordinal,index) offeredIndex)
              let binder = Native.nativeGlobalIdentity global
              unless (resolutionImport row == observation && resolutionBinder row == binder)
                (Left "native Original resolution differs from its exact binding pairs or binder")
              let (u,m,v,targetOrdinal) = resolutionTarget row
                  targetId = NativeArtifact targetArtifact
              target <- maybe (Left "native Original resolution target lacks its admitted census") Right
                (Map.lookup (u,m,v) carriers)
              unless ((nativeCensusOwner <$> Map.lookup targetId receipts) == Just target)
                (Left "native Original resolution differs from its historical Original artifact")
              children <- requireTarget "native Original resolution target lacks its exact available group binder"
                (targetId,targetOrdinal) binder
              pure (children,[ResolvedOriginal (carrier,ordinal,index) row])
            Native.NativeSourceImport target targetOrdinal binder -> do
              children <- case Map.lookup (physicalKey target) carriers of
                Just actual -> do
                  unless (actual == target)
                    (Left "native source dependency differs from its sealed destination carrier")
                  sourceTarget artifact carrier target targetOrdinal binder
                Nothing | fromHistory -> Left "historical native source dependency lacks its sealed destination carrier"
                        | otherwise -> pure []
              pure (children,[ResolvedSource target targetOrdinal binder])
            _ -> pure ([],[])
        pure ((artifact,ordinal),concatMap fst edges,concatMap snd edges)
      match fromHistory (artifact,(census,groups)) =
        traverse (matchGroup fromHistory artifact census) groups
      visit _ seen [] = seen
      visit edges seen (key:rest)
        | Set.member key seen = visit edges seen rest
        | otherwise = visit edges (Set.insert key seen) (Map.findWithDefault [] key edges ++ rest)
  unless (Map.disjoint oldGroups directGroups)
    (Left "historical native groups overlap the direct selection")
  unless (length offered == Map.size offeredIndex) (Left "duplicate native Original resolution source observation")
  forM_ selections $ \(artifact,(census,_)) -> do
    let carrier = nativeCensusOwner census
    unless (Map.lookup (physicalKey carrier) carriers == Just carrier)
      (Left "conflicting exact native carrier seals for one version")
    unless (Map.lookup artifact receipts == Just census)
      (Left "one Original artifact has incompatible native census observations")
  currentRows <- concat <$> traverse (match False) current
  historicalRows <- concat <$> traverse (match True) history
  let dependencies = Map.fromList [(key,edges) | (key,edges,_) <- historicalRows]
      roots = concat [edges | (_,edges,_) <- currentRows]
      matched = [(key,[row]) | (_,_,uses) <- currentRows ++ historicalRows, ResolvedOriginal key row <- uses]
      sources = [(target,ordinal,binder) | (_,_,uses) <- currentRows, ResolvedSource target ordinal binder <- uses]
  unless (length matched == Map.size offeredIndex)
    (Left "native Original resolutions differ from available census observations")
  unless (visit dependencies Set.empty roots == historicalKeys)
    (Left "historical native groups exceed the reached source closure")
  pure (NativeDependencyIndex (Map.fromListWith (++) matched) sources)

selectedCensusProducts :: [OfferedNativeProduct] -> Map.Map InterfaceOwner AdmittedOriginalCensus -> IO [ExactScopeOriginal]
selectedCensusProducts offered admitted = forM offered $ \(OfferedNativeProduct product (NativeOrdinalSelection ordinals) _ _ classify _) -> do
  let key = (originalUnit product,originalModule product)
  case Map.lookup key admitted of
    Just row -> do
      let full = admittedProduct row
          census = admittedCensus row
          availability = admittedAvailability row
      groups <- either fail pure (selectNativeCensusGroups census ordinals)
      let selected = product {originalGroups=groups}
      validateNativeSelection selected full census availability
      pure (classifyOriginal classify selected)
    Nothing -> fail "selected native owner lacks its authenticated census"

rowOwner :: InterfaceRow -> InterfaceOwner
rowOwner (iface,_,_) = (exactUnit iface,exactModule iface)

-- Batch additions before checking requirements: an original can depend on a
-- later new owner. No partially assembled scope reaches a compiler consumer.
extendExactScopeInputs :: ExactScope -> [(InterfaceRow,ExactInterfaceEvidence)]
  -> IO (Either String ExactScope)
extendExactScopeInputs scope offered = do
  checked <- try (do
    let AdmittedScopeInputs order previous roots census custody = scopeInputs scope
    (inputs,added) <- foldM insert (previous,[]) offered
    let prospective = AdmittedScopeInputs (order ++ map (rowOwner . fst) added) inputs roots census custody
    validateInputClosure (scopeProducerSha256 scope) prospective (scopeProducts scope)
    (_,base) <- captureRequestInputs (scopeCapturedInputs scope) (const (pure ()))
    transferred <- either fail pure (transferRequestInputBodies (concat [canonicalBodies proof | (_,ModuleInterfaceEvidence proof) <- offered]
      ++ concat [localBodies (localNativeProof native) | (_,LocalNativeDeclarationEvidence native) <- offered]) base)
    (union,captured) <- captureRequestInputTokens (Just transferred) $ \readToken -> do
      forM_ added $ \((iface,packages,sha),evidence) -> do
        let capture reader = do
              let readInput path bound = artifactBytes <$> reader path bound
              payload <- readInput (exactPath iface) (32 * 1024 * 1024)
              unless (digest payload == exactSha256 iface) (fail "extended interface bytes differ from their seal")
              packageBytes <- readInput packages (4 * 1024 * 1024)
              unless (digest packageBytes == sha) (fail "extended package imports differ from their seal")
              case evidence of
                ModuleInterfaceEvidence proof -> do
                  certificate <- readInput (canonicalCertificatePath proof) (4 * 1024 * 1024)
                  unless (digest certificate == canonicalCertificateSha256 proof) (fail "extended canonical certificate changed")
                  forM_ (canonicalCoreArtifact proof) $ \core -> do
                    bytes <- readInput (canonicalCorePath core) (32 * 1024 * 1024)
                    unless (digest bytes == canonicalCoreSha256 core) (fail "extended defining Core changed")
                LocalNativeDeclarationEvidence native -> do
                  -- The native issuer owns its complete proof, including source and
                  -- finalized Core linkage. Capture follows that current admission.
                  revalidateLocalFinalizedAdmission (localNativeProof native) >>= either fail pure
                  forM_ (localFinalizedCore (localNativeProof native)) $ \(path,seal) -> do
                    bytes <- readInput path (32 * 1024 * 1024)
                    unless (digest bytes == seal) (fail "extended local defining Core changed")
                _ -> pure ()
        case evidence of
          ModuleInterfaceEvidence proof -> withCanonicalInputReader transferred proof readToken capture
          _ -> capture readToken
      let readInput path bound = artifactBytes <$> readToken path bound
      forM_ [product | product <- scopeProducts scope
          , not (maybe False (\inputs -> requestInputRetained inputs (originalProductPath product)
              (originalProductSha256 product)) (scopeCapturedInputs scope))] $ \product -> do
        bytes <- readInput (originalProductPath product) (64 * 1024 * 1024)
        unless (digest bytes == originalProductSha256 product) (fail "extended original product changed")
      extendAdmittedPackageImportsWith readInput roots (map fst added) >>= either fail pure
    retainCapturedInputs captured scope {scopeInputs=AdmittedScopeInputs (order ++ map (rowOwner . fst) added) inputs union census custody})
    :: IO (Either IOException ExactScope)
  pure (either (Left . show) Right checked)
  where
    insert (selected,added) (row,evidence) = case Map.lookup (rowOwner row) selected of
      Nothing -> pure (Map.insert (rowOwner row) (ScopeInterfaceInput row evidence) selected,
        added ++ [(row,evidence)])
      Just old | old == ScopeInterfaceInput row evidence -> pure (selected,added)
      _ -> fail "exact input extension conflicts with an admitted original owner"

-- Lexical roots and their interface evidence enter one immutable generation.
-- Native products enter only through authenticated census admission.
extendExactScopeGeneration :: ExactScope -> [(InterfaceRow,ExactInterfaceEvidence)]
  -> [((String,String),[(String,String)])]
  -> IO (Either String ExactScope)
extendExactScopeGeneration scope offered lexical = do
  let oldLexical = Map.fromList (scopeLexical scope)
      merge selected values = foldM (\known (key,value) -> case Map.lookup key known of
        Just previous | previous /= value -> Left "scope generation replaces an admitted owner"
        _ -> Right (Map.insert key value known)) selected values
      admittedOwners = Set.fromList (map rowOwner (scopeInterfaces scope ++ map fst offered))
      lexicalOwners = Set.union (Map.keysSet oldLexical) (Set.fromList (map fst lexical))
  if Set.size (Set.fromList (map fst lexical)) /= length lexical
    then pure (Left "scope generation repeats a lexical owner")
    else
     case merge oldLexical lexical of
       Right _ | all (\(key,requirements) -> key `Set.member` admittedOwners
           && all (`Set.member` lexicalOwners) requirements) lexical ->
         extendExactScopeInputs (scope
           { ownedScopeLexical=scopeLexical scope ++ [entry | entry@(key,_) <- lexical, Map.notMember key oldLexical] }) offered
       Left reason -> pure (Left reason)
       _ -> pure (Left "scope generation lexical edge leaves admitted interface owners")

canonicalRequirementsSelected :: Map.Map (String,String) String -> ExactIfaceArtifact -> CanonicalInterfaceProof -> Bool
canonicalRequirementsSelected seals artifact proof =
  Map.keysSet (canonicalRequirements proof) == Set.fromList (exactRequirements artifact)
    && all (\(key,sha) -> Map.lookup key seals == Just sha) (Map.toAscList (canonicalRequirements proof))

validateInputClosure :: String -> AdmittedScopeInputs -> [ExactProduct] -> IO ()
validateInputClosure producer inputs products = do
  let rows = inputRows inputs
      interfaces = Map.fromList [(rowOwner row,row) | row <- rows]
      seals = Map.map (exactSha256 . firstOfThree) interfaces
      matching requirements = all (\(key,sha) -> Map.lookup key seals == Just sha) (Map.toAscList requirements)
  forM_ (Map.toAscList (inputEvidence inputs)) $ \(key,evidence) -> do
    let row@(iface,_,packagesSha) = interfaces Map.! key
    unless (all (`Map.member` interfaces) (exactRequirements iface))
      (fail "exact interface requirements leave the selected closure")
    case evidence of
      ModuleInterfaceEvidence proof -> do
        let facts = canonicalFacts proof
        unless (certificateProducer facts == producer && certificateOwner facts == key
            && certificateInterface facts == exactSha256 iface && certificatePackages facts == packagesSha
            && certificateCore facts == (canonicalCoreSha256 <$> canonicalCoreArtifact proof))
          (fail "canonical module certificate differs from exact owner or payload")
        unless (canonicalRequirementsSelected seals iface proof)
          (fail "canonical module requirements differ from selected exact interfaces")
      LocalNativeDeclarationEvidence native -> do
        let proof = localNativeProof native
        unless (localNativeOwner native == key && localFinalizedInterface proof == row)
          (fail "local finalization differs from its captured interface")
        unless (matching (localFinalizedRequirements proof))
          (fail "local finalization requirements leave its exact closure")
      _ -> pure ()
  forM_ products $ \product' -> do
    let key = (originalUnit product',originalModule product')
        hasCore = case Map.lookup key (inputEvidence inputs) of
          Just (ModuleInterfaceEvidence proof) -> isJust (canonicalCoreArtifact proof)
          Just (LocalNativeDeclarationEvidence native) -> isJust (localFinalizedCore (localNativeProof native))
          _ -> False
    unless (Map.lookup key seals == Just (originalIfaceSha256 product') && hasCore)
      (fail "exact interface evidence is incomplete or lacks native module proof")
  let AdmittedScopeInputs _ _ _ census _ = inputs
  forM_ (Map.toAscList census) $ \(key,row) ->
    case [product' | product' <- products, (originalUnit product',originalModule product') == key] of
      [selected] -> validateNativeSelection selected (admittedProduct row) (admittedCensus row) (admittedAvailability row)
      _ -> fail "admitted native census lacks its unique scope product"
  where firstOfThree (value,_,_) = value

observeSeal :: FileObservations -> FilePath -> Maybe Int -> String -> String -> IO ()
observeSeal observations path bound expected reason =
  observeSealWith observations path bound expected (userError reason)

observeSealWith :: Exception failure => FileObservations -> FilePath -> Maybe Int -> String -> failure -> IO ()
observeSealWith observations path bound expected failure = do
  observed <- observeFile observations path bound
  unless (observedSha256 observed == expected) (throwIO failure)

data ParsedInterfaceEvidence
  = ParsedModuleEvidence CanonicalInterfaceDescriptor
  | ParsedJoinEvidence
  | ParsedValueEvidence

-- Source originals share one canonical proof across capture and persistence.
-- Protected native declarations retain their independent local admission.
data CanonicalInterfaceAdmission
  = ModuleInterfaceAdmission CanonicalInterfaceProof
  | LocalInterfaceAdmission LocalFinalizedAdmission
  deriving (Eq, Show)

scopeCanonicalInterfaces :: ExactScope -> Map.Map (String,String) CanonicalInterfaceAdmission
scopeCanonicalInterfaces scope = Map.mapMaybe select (scopeInterfaceEvidence scope)
  where
    select (ModuleInterfaceEvidence proof) = Just (ModuleInterfaceAdmission proof)
    select (LocalNativeDeclarationEvidence native) = Just (LocalInterfaceAdmission (localNativeProof native))
    select _ = Nothing

localBodies :: LocalFinalizedAdmission -> [(FilePath,ArtifactBytes)]
localBodies admission =
  let (iface,packages,_) = localFinalizedInterface admission
  in [(exactPath iface,localFinalizedInterfaceBody admission),(packages,localFinalizedPackageBody admission)]
    ++ [(path,body) | Just (path,_) <- [localFinalizedCore admission], Just body <- [localFinalizedCoreBody admission]]

-- GHC executable imports select source originals only. Native authored
-- declarations retain their independent runtime execution authority.
scopeSourceOriginalInterfaces :: ExactScope -> Map.Map (String,String) CanonicalInterfaceAdmission
scopeSourceOriginalInterfaces scope = Map.mapMaybe select (scopeInterfaceEvidence scope)
  where
    select (ModuleInterfaceEvidence proof)
      | isSourceOriginal (canonicalOrigin proof) = Just (ModuleInterfaceAdmission proof)
    select _ = Nothing

scopeModuleInterfaceProofs :: ExactScope -> Map.Map (String,String) CanonicalInterfaceProof
scopeModuleInterfaceProofs = Map.mapMaybe select . scopeInterfaceEvidence
  where
    select (ModuleInterfaceEvidence proof) = Just proof
    select _ = Nothing

-- TYPE custody may authenticate a shipped host representation without selecting
-- SOURCE execution. Preserve the exact admitted interface owner and proof kind.
worldTypeCanonicalInterfaceAdmission
  :: WorldTypeClosureEntry -> Either String (Maybe CanonicalInterfaceAdmission)
worldTypeCanonicalInterfaceAdmission entry = case worldTypeEntryEvidence entry of
  ModuleInterfaceEvidence proof -> checked (ModuleInterfaceAdmission proof)
  LocalNativeDeclarationEvidence native -> checked (LocalInterfaceAdmission (localNativeProof native))
  _ -> Right Nothing
  where
    expected = worldTypeEntryArtifact entry
    checked admission = do
      let (actual,_,_) = case admission of
            ModuleInterfaceAdmission proof -> canonicalInterfaceInput proof
            LocalInterfaceAdmission proof -> localFinalizedInterface proof
      unless ((exactUnit actual,exactModule actual,exactSha256 actual,exactRequirements actual)
          == (exactUnit expected,exactModule expected,exactSha256 expected,exactRequirements expected))
        (Left "World TYPE origin differs from its authenticated interface owner")
      Right (Just admission)

admittedInterfaceHomeUnits :: CanonicalInterfaceAdmission -> Set.Set String
admittedInterfaceHomeUnits (ModuleInterfaceAdmission proof) = canonicalHomeUnits proof
admittedInterfaceHomeUnits (LocalInterfaceAdmission proof) = localFinalizedHomeUnits proof

admittedInterfaceSourceSha256 :: CanonicalInterfaceAdmission -> String
admittedInterfaceSourceSha256 (ModuleInterfaceAdmission proof) = canonicalSourceSha256 proof
admittedInterfaceSourceSha256 (LocalInterfaceAdmission proof) = localFinalizedSourceSha256 proof

data CanonicalAdmissionKind
  = CanonicalSourceOrigin
  | CanonicalAuthoredDeclarationOrigin Generation
  | LocalNativeDeclarationOrigin
  deriving (Eq, Show)

-- GHC selects the owner and source label. Only the compiling operation's
-- source namespace can interpret that label, even when the path also exists
-- on the host.
data ShippedSources
  = PhysicalSources
  | CapturedSources !World.WorldSources
  -- An exact host request hydrates selected TYPE interfaces with no lexical
  -- imports. Bind the proof to that same decoded interface in the HPT.
  | HydratedTypeSources ![(ExactIfaceArtifact,ModIface)]

data ShippedHomeModuleOrigin
  = ShippedPhysicalSource
  | ShippedCapturedSource
  | ShippedCanonicalSource CanonicalAdmissionKind String
  deriving (Eq, Show)

data ShippedHomeModuleRefusal
  = ShippedModuleNotFound String
  | ShippedModuleAmbiguous String
  | ShippedModulePackageUnavailable String
  | ShippedModuleOutsideHome (String,String)
  | ShippedSourceReadFailed (String,String) FilePath IOException
  | ShippedCapturedSourceAbsent (String,String) FilePath
  | ShippedCapturedSourceUnavailable (String,String) FilePath
  | ShippedSourceOutsideCapture (String,String) FilePath
  | ShippedSourceMismatch (String,String) String String
  | ShippedTypeInterfaceMismatch (String,String)
  | ShippedSourceProofMissing (String,String)
  | ShippedSourceProofOwnerMismatch (String,String) (String,String)
  | ShippedSourceProofMismatch (String,String) CanonicalAdmissionKind String String
  deriving (Show)

-- Formatting and time require current source. Only providers that also
-- authenticate virtual interfaces supply admissions to the resolver below.
resolveShippedHomeModule :: ShippedSources -> HscEnv
  -> String -> BS.ByteString -> IO (Maybe Module)
resolveShippedHomeModule sources env name expected =
  fmap (either (const Nothing) (Just . fst))
    (resolveShippedHomeModuleWithEvidence sources env Map.empty name expected)

resolveShippedHomeModuleWithEvidence :: ShippedSources -> HscEnv
  -> Map.Map (String,String) CanonicalInterfaceAdmission
  -> String -> BS.ByteString
  -> IO (Either ShippedHomeModuleRefusal (Module,ShippedHomeModuleOrigin))
resolveShippedHomeModuleWithEvidence sources env admitted name expected = case sources of
  PhysicalSources -> fromFinder $ \exactHome source -> do
    actual <- try (BS.readFile source)
    pure $ case actual of
      Left failure -> Left (ShippedSourceReadFailed (owner exactHome) source failure)
      Right bytes -> verify exactHome ShippedPhysicalSource bytes
  CapturedSources captured -> fromFinder $ \exactHome source ->
    pure $ case World.lookupPath captured source of
      World.Present file -> verify exactHome ShippedCapturedSource (World.sourceBytes file)
      World.Absent -> Left (ShippedCapturedSourceAbsent (owner exactHome) source)
      World.Unavailable -> Left (ShippedCapturedSourceUnavailable (owner exactHome) source)
      World.Outside -> Left (ShippedSourceOutsideCapture (owner exactHome) source)
  HydratedTypeSources loaded -> case lookupHpt (hsc_HPT env) requested of
    Nothing -> pure (Left (ShippedModuleNotFound name))
    Just home -> do
      let interface = hm_iface home
          exactHome = mi_module interface
          mismatch = Left (ShippedTypeInterfaceMismatch (owner exactHome))
      case canonical exactHome of
        Left refusal -> pure (Left refusal)
        Right (proof,origin) -> case [iface | (artifact,iface) <- loaded, sameExactInterfaceIdentity proof artifact] of
          [selected] -> do
            issued <- evaluate selected >>= makeStableName
            installed <- evaluate interface >>= makeStableName
            pure $ if issued == installed && moduleName exactHome == requested && inHome exactHome
              then Right (exactHome,origin) else mismatch
          _ -> pure mismatch
  where
    requested = mkModuleName name
    inHome exactHome = moduleUnit exactHome == homeUnitAsUnit (hsc_home_unit env)
    fromFinder readSource = do
      found <- findImportedModule env requested NoPkgQual
      case found of
        Found location exactHome
          | not (inHome exactHome) -> pure (Left (ShippedModuleOutsideHome (owner exactHome)))
          | otherwise -> case ml_hs_file location of
              Just source -> readSource exactHome source
              Nothing -> pure $ (\(_,origin) -> (exactHome,origin)) <$> canonical exactHome
        FoundMultiple _ -> pure (Left (ShippedModuleAmbiguous name))
        NoPackage _ -> pure (Left (ShippedModulePackageUnavailable name))
        NotFound {} -> pure (Left (ShippedModuleNotFound name))
    canonical exactHome = case Map.lookup (owner exactHome) admitted of
      Nothing -> Left (ShippedSourceProofMissing (owner exactHome))
      Just proof -> do
        let (artifact,_,_) = case proof of
              ModuleInterfaceAdmission original -> canonicalInterfaceInput original
              LocalInterfaceAdmission original -> localFinalizedInterface original
            actualOwner = (exactUnit artifact,exactModule artifact)
            kind = case proof of
              ModuleInterfaceAdmission original -> case canonicalOrigin original of
                SourceOriginal _ -> CanonicalSourceOrigin
                NativeAuthoredDeclaration generation -> CanonicalAuthoredDeclarationOrigin generation
              LocalInterfaceAdmission _ -> LocalNativeDeclarationOrigin
            actual = admittedInterfaceSourceSha256 proof
        unless (actualOwner == owner exactHome)
          (Left (ShippedSourceProofOwnerMismatch (owner exactHome) actualOwner))
        unless (actual == digest expected)
          (Left (ShippedSourceProofMismatch (owner exactHome) kind (digest expected) actual))
        Right (artifact,ShippedCanonicalSource kind actual)
    verify exactHome origin bytes
      | bytes == expected = Right (exactHome,origin)
      | otherwise = Left (ShippedSourceMismatch (owner exactHome) (digest expected) (digest bytes))
    owner value = (unitString (moduleUnit value),moduleNameString (moduleName value))

admittedInterfaceRequirements :: CanonicalInterfaceAdmission -> Map.Map (String,String) String
admittedInterfaceRequirements (ModuleInterfaceAdmission proof) = canonicalRequirements proof
admittedInterfaceRequirements (LocalInterfaceAdmission proof) = localFinalizedRequirements proof

admittedInterfaceCore :: CanonicalInterfaceAdmission -> Maybe (FilePath,String)
admittedInterfaceCore (ModuleInterfaceAdmission proof) =
  (\core -> (canonicalCorePath core,canonicalCoreSha256 core)) <$> canonicalCoreArtifact proof
admittedInterfaceCore (LocalInterfaceAdmission proof) = localFinalizedCore proof

-- An uncaptured descriptor can be inspected but cannot reach an executable
-- consumer. Every executable entry point requires explicitly acquired custody.
admittedInterfaceCoreBytes :: CanonicalInterfaceAdmission -> IO BS.ByteString
admittedInterfaceCoreBytes = fmap artifactBytes . admittedInterfaceCoreBody

admittedInterfaceCoreBody :: CanonicalInterfaceAdmission -> IO ArtifactBytes
admittedInterfaceCoreBody (ModuleInterfaceAdmission proof) = do
  (path,sha) <- maybe (fail "admitted interface has no defining Core") pure (admittedInterfaceCore (ModuleInterfaceAdmission proof))
  canonicalProofOriginalBody proof path sha
admittedInterfaceCoreBody (LocalInterfaceAdmission proof) =
  maybe (fail "local defining Core has not been captured for execution") pure (localFinalizedCoreBody proof)

-- Already captured canonical proofs cannot regain filesystem authority when
-- promoted or transferred. Descriptor proofs retain explicit fresh admission.
withCanonicalInputReader :: RequestOriginalInputs -> CanonicalInterfaceProof
  -> RequestInputTokenReader -> (RequestInputTokenReader -> IO a) -> IO a
withCanonicalInputReader inputs proof fresh action = case proofInputCustody proof of
  DescriptorInputs -> action fresh
  CapturedCanonicalInputs _ -> fst <$> withCapturedRequestInputTokens inputs action

data CanonicalInterfaceUse = MetadataInterfaceUse | ExecutableInterfaceUse
  deriving (Eq, Show)

-- Only the existing capture operation can issue metadata readiness. The
-- wrapper promises certificate/interface/package custody, never old Core or
-- native execution permission. Captured partial descriptors cannot issue it.
newtype CapturedCanonicalMetadata = CapturedCanonicalMetadata CanonicalInterfaceProof

capturedCanonicalMetadataProof :: CapturedCanonicalMetadata -> CanonicalInterfaceProof
capturedCanonicalMetadataProof (CapturedCanonicalMetadata proof) = proof

captureCanonicalMetadata :: Maybe ExactScope -> CanonicalInterfaceProof -> IO CapturedCanonicalMetadata
captureCanonicalMetadata scope proof = do
  captured <- captureCanonicalProofs scope [(proof,MetadataInterfaceUse)] >>= \case
    [selected] -> pure selected
    _ -> fail "canonical metadata capture lost its selected owner"
  let (iface,packages,packageSha) = canonicalInterfaceInput captured
  _ <- canonicalProofInterfaceBody captured iface
  _ <- canonicalProofOriginalBody captured packages packageSha
  pure (CapturedCanonicalMetadata captured)

-- The current compiler supplies the Core body. Keep its expected seal, but
-- reserve only metadata in the receiving request. Other projections may still
-- promote the unmodified proof for execution after its files have gone away.
captureRecompiledMetadata :: CanonicalInterfaceProof -> IO CapturedCanonicalMetadata
captureRecompiledMetadata proof = captureCanonicalMetadata Nothing metadata
  where
    metadata = case (proofInputCustody proof, canonicalCoreArtifact proof) of
      (CapturedCanonicalInputs bodies, Just core) ->
        proof {proofInputCustody = CapturedCanonicalInputs (Map.delete (canonicalCorePath core) bodies)}
      _ -> proof

-- Optional metadata validation retains no payload. Promotion captures every
-- selected original input in one owner; only executable use requires Core.
captureCanonicalProofs :: Maybe ExactScope -> [(CanonicalInterfaceProof,CanonicalInterfaceUse)]
  -> IO [CanonicalInterfaceProof]
captureCanonicalProofs scope selections = do
  let proofs = map fst selections
  (_,base) <- captureRequestInputs (scope >>= scopeCapturedInputs) (const (pure ()))
  transferred <- either fail pure (transferRequestInputBodies (concatMap canonicalBodies proofs) base)
  (_,captured) <- captureRequestInputTokens (Just transferred) $ \reader ->
    forM_ selections $ \(proof,use) -> withCanonicalInputReader transferred proof reader $ \reader -> do
      let (iface,packages,packageSha) = proofInterfaceInput proof
      sealedInput reader (canonicalCertificatePath proof) (4 * 1024 * 1024)
        (canonicalCertificateSha256 proof)
      sealedInput reader (exactPath iface) (32 * 1024 * 1024) (exactSha256 iface)
      sealedInput reader packages (4 * 1024 * 1024) packageSha
      forM_ (proofNativeInput proof) $ \(path,sha) ->
        sealedInput reader path (64 * 1024 * 1024) sha
      case use of
        MetadataInterfaceUse -> pure ()
        ExecutableInterfaceUse -> captureCoreWith reader (ModuleInterfaceAdmission proof)
  owner <- maybe (fail "canonical execution graphs exceed request capture budget") pure
    (retainRequestEncodedBytes (concatMap (map executionGraphBody . proofExecutionGraphs) proofs) captured)
  pure [bindCanonicalProofInputs owner proof | proof <- proofs]
  where
    sealedInput reader path bound sha = do
      body <- reader path bound
      unless (artifactSha256 body == sha) (fail ("canonical original input changed during capture: " ++ path))

canonicalProofInterfaceBytes :: CanonicalInterfaceProof -> ExactIfaceArtifact -> IO BS.ByteString
canonicalProofInterfaceBytes proof iface = artifactBytes <$> canonicalProofInterfaceBody proof iface

canonicalProofInterfaceBody :: CanonicalInterfaceProof -> ExactIfaceArtifact -> IO ArtifactBytes
canonicalProofInterfaceBody proof iface = do
  let (selected,_,_) = proofInterfaceInput proof
  unless (selected == iface) (fail "canonical interface leaves its captured original owner")
  case proofInputCustody proof of
    CapturedCanonicalInputs bodies -> case Map.lookup (exactPath iface) bodies of
      Just body | artifactSha256 body == exactSha256 iface -> pure body
      _ -> fail "canonical interface is absent or differs from its selected seal"
    DescriptorInputs -> fail "canonical interface has not been captured for consumption"

canonicalProofOriginalBytes :: CanonicalInterfaceProof -> FilePath -> String -> IO BS.ByteString
canonicalProofOriginalBytes proof path sha = artifactBytes <$> canonicalProofOriginalBody proof path sha

canonicalProofOriginalBody :: CanonicalInterfaceProof -> FilePath -> String -> IO ArtifactBytes
canonicalProofOriginalBody proof path sha = case proofInputCustody proof of
  CapturedCanonicalInputs bodies -> case Map.lookup path bodies of
    Just body | artifactSha256 body == sha -> pure body
    _ -> fail "canonical original is absent or differs from its selected seal"
  DescriptorInputs -> fail "canonical originals have not been captured for consumption"

revalidateCanonicalProofInputs :: [CanonicalInterfaceProof] -> IO (Either String ())
revalidateCanonicalProofInputs proofs = pure (() <$ mapM capturedOwner proofs)
  where
    capturedOwner proof = case proofInputCustody proof of
      CapturedCanonicalInputs bodies ->
        let required = filter (\(path,_) -> maybe True ((/=path) . canonicalCorePath) (canonicalCoreArtifact proof)) (canonicalInputSeals proof)
        in unless (all (\(path,sha) -> maybe False ((==sha) . artifactSha256) (Map.lookup path bodies)) required)
          (Left "canonical originals lack selected captured bodies")
      DescriptorInputs -> Left "canonical originals have not been captured for publication"

-- A retained support row changes paths, never its authenticated facts. The
-- request owner records aliases of the one captured payload for durable copies.
relocateCanonicalInterfaceProof :: CanonicalInterfaceProof -> InterfaceRow -> Maybe (FilePath,String)
  -> Either String CanonicalInterfaceProof
relocateCanonicalInterfaceProof proof row@(iface,packages,packageSha) native = do
  let (oldIface,oldPackages,oldPackageSha) = proofInterfaceInput proof
  unless (iface {exactPath=exactPath oldIface} == oldIface && packageSha == oldPackageSha
      && fmap snd native == fmap snd (proofNativeInput proof))
    (Left "retained canonical row changes its authenticated original facts")
  owner <- case proofInputCustody proof of
    CapturedCanonicalInputs captured -> Right captured
    DescriptorInputs -> Left "retained canonical row lacks captured custody"
  relocated <- foldM (\bodies (new,old,sha) -> case Map.lookup old bodies of
      Just body | artifactSha256 body == sha -> Right (Map.insert new body bodies)
      _ -> Left "retained canonical alias lacks selected bytes") owner
    ([(exactPath iface,exactPath oldIface,exactSha256 iface),(packages,oldPackages,packageSha)]
      ++ [(new,old,sha) | Just (new,sha) <- [native], Just (old,_) <- [proofNativeInput proof]])
  pure proof {proofInterfaceInput=row,proofNativeInput=native,proofInputCustody=CapturedCanonicalInputs relocated}

scopeOriginalBytes :: ExactScope -> FilePath -> String -> IO BS.ByteString
scopeOriginalBytes scope path sha = do
  owner <- maybe (fail "exact scope input custody is not sealed") pure (scopeCapturedInputs scope)
  capturedRequestInput owner path sha

captureCoreWith :: RequestInputTokenReader -> CanonicalInterfaceAdmission -> IO ()
captureCoreWith reader admission = do
  (path,sha) <- maybe (fail "admitted interface has no defining Core") pure (admittedInterfaceCore admission)
  body <- reader path (32 * 1024 * 1024)
  unless (artifactSha256 body == sha) (fail ("admitted defining Core changed during capture: " ++ path))

scopeInterfaceBytes :: ExactScope -> ExactIfaceArtifact -> IO BS.ByteString
scopeInterfaceBytes scope iface = artifactBytes <$> scopeInterfaceToken scope iface

scopeInterfaceToken :: ExactScope -> ExactIfaceArtifact -> IO ArtifactBytes
scopeInterfaceToken scope iface = do
  inputs <- maybe (fail "exact scope input custody is not sealed") pure (scopeCapturedInputs scope)
  unless (iface `elem` ([selected | (selected,_,_) <- scopeInterfaces scope] ++ scopeValueInterfaces scope))
    (fail "interface is outside the admitted scope")
  capturedRequestInputToken inputs (exactPath iface) (exactSha256 iface)

readScopedInterfaces :: HscEnv -> ExactScope -> [ExactIfaceArtifact]
  -> IO (Either String [(ExactIfaceArtifact,ModIface)])
readScopedInterfaces env scope artifacts = do
  decoder <- scopeIfaceDecoder scope
  readCapturedExactIfaceArtifacts decoder (scopeInterfaceToken scope) env artifacts

readScopedInterfaceClosure :: HscEnv -> ExactScope -> [ExactIfaceArtifact] -> [ExactIfaceArtifact]
  -> IO (Either String CapturedInterfaceInputs)
readScopedInterfaceClosure env scope originals values = do
  decoder <- scopeIfaceDecoder scope
  decoded <- readCapturedExactIfaceClosureWithCheckedValues decoder (scopeInterfaceToken scope) env originals values
  case decoded of
    Left reason -> pure (Left reason)
    Right captured -> do
      let AdmittedScopeInputs _ rows roots _ _ = scopeInputs scope
          requested = Set.fromList [(exactUnit artifact,exactModule artifact) | artifact <- originals ++ values]
          -- Purpose aliases can omit advisory requirements. Promote the
          -- captured primary only against its complete admitted row, retaining
          -- the aliases whose byte/closure association the reader checked.
          checked = [(selected,path,sha)
            | (key,ScopeInterfaceInput (selected,path,sha) CheckedValueEvidence) <- Map.toAscList rows
            , key `Set.member` requested]
      if null checked then pure (Right captured) else do
        valid <- validateAdmittedPackageSelection env roots
        case valid of
          Left reason -> pure (Left reason)
          Right () -> do
            custody <- maybe (fail "checked scope lacks its captured input owner") pure (scopeCapturedInputs scope)
            packages <- forM checked $ \(artifact,path,sha) -> do
              body <- capturedRequestInputToken custody path sha
              pure (artifact,body)
            pure (admitCheckedValueInputs captured packages)

validateExactScopeEnvironment :: HscEnv -> ExactScope -> IO (Either String ())
validateExactScopeEnvironment env scope = do
  let AdmittedScopeInputs _ _ roots _ _ = scopeInputs scope
  validateAdmittedPackageSelection env roots

data ExactScopeRequestFailure = ExactScopeRequestChanged FilePath
  deriving (Eq, Show)

instance Exception ExactScopeRequestFailure

-- Carried admission retains captured inputs but cannot authorize a changed
-- request envelope. Check once before source work; publication still observes
-- the envelope independently to reject drift during compilation.
validateExactScopeRequest :: ExactScope -> IO ()
validateExactScopeRequest scope = withFileObservations $ \observations ->
  observeSealWith observations (scopeManifestPath scope) (Just (4 * 1024 * 1024))
    (scopeRequestSha256 scope) (ExactScopeRequestChanged (scopeManifestPath scope))

data CanonicalModuleCertificate = CanonicalModuleCertificate
  { certificateProducer :: String
  , certificateHomeUnits :: Set.Set String
  , certificateOwner :: (String,String)
  , certificateSource :: String
  , certificateInterface :: String
  , certificatePackages :: String
  , certificateCore :: Maybe String
  , certificateRequirements :: Map.Map (String,String) String
  , certificateOrigin :: CanonicalOrigin
  } deriving (Eq, Show)

data ExactProduct = ExactProduct
  { originalUnit :: String, originalModule :: String
  , originalVersion :: String, originalIfaceSha256 :: String
  , originalProductSha256 :: String, originalProductPath :: FilePath
  , originalGroups :: [ExactOriginalGroup]
  } deriving (Eq, Show)

originalGroupFromProjected :: ProjectedGroup -> ExactOriginalGroup
originalGroupFromProjected group = ExactOriginalGroup
  (fromIntegral (projectedOriginalOrdinal group)) (projectedBinders group)
  [(globalIdentity global, globalRequiredGeneration global == Nothing)
   | global <- projectedGlobals (projectedBody group)]

-- Attach provenance after native originals have been promoted. Recipes can
-- supplement execution only for the exact native inventory already present;
-- neither their owner rows nor their dependency graph grants lexical imports.
extendExactExecutionSources :: [ExecutionSourceGraph] -> [ExecutionSourceRef]
  -> ExactScope -> Either ExecutionSourceFailure ExactScope
extendExactExecutionSources offeredGraphs offeredRefs scope = do
  admitted <- extendExactExecutionSourcesWithinBudget offeredGraphs offeredRefs scope
  maybe (Left (ExecutionSourceIncomplete ("","candidate execution parcel"))) Right admitted

-- Fresh transaction recipes are optional until demanded by a splice. Validate
-- all advertised originals before withholding a recipe at the parcel budget.
extendExactExecutionSourcesWithinBudget :: [ExecutionSourceGraph] -> [ExecutionSourceRef]
  -> ExactScope -> Either ExecutionSourceFailure (Maybe ExactScope)
extendExactExecutionSourcesWithinBudget offeredGraphs offeredRefs scope = do
  graphMap <- foldM insertGraph Map.empty (scopeExecutionGraphs scope ++ offeredGraphs)
  references <- foldM insertReference Map.empty (scopeExecutionOwners scope ++ offeredRefs)
  mapM_ (validateReference graphMap) (Map.elems references)
  forM_ offeredRefs $ \reference -> do
    _ <- executionSourceOriginalClosure (Map.elems graphMap) [reference]
    pure ()
  -- Current native admission can replace/reject a dependency while leaving
  -- its import ABI valid. Withhold that optional execution root transitively;
  -- the unchanged native product remains useful, and a later demanded splice
  -- still refuses the missing capability.
  available <- fmap concat $ mapM (\reference ->
    case executionSourceClosure (Map.elems graphMap) (Map.elems references) (scopeExecutionNativeOwners scope)
        [executionIdentityKey (executionRefIdentity reference)] of
      Right closureNodes -> Right [(reference,closureNodes)]
      Left (ExecutionSourceUnavailable _) -> Right []
      Left refusal -> Left refusal) offeredRefs
  let nodes = concatMap snd available
  let selectedRefs = [reference | node <- nodes
        , Just reference <- [Map.lookup (executionIdentityKey (executionNodeIdentity node)) references]]
  needed <- foldM (retainGraph graphMap) Set.empty
    [(executionRefIdentity reference,executionRefGraph reference) | reference <- selectedRefs]
  retainedReferences <- foldM insertReference Map.empty (scopeExecutionOwners scope ++ map fst available)
  let kept = Set.union (Set.map snd needed) (Set.fromList (map executionGraphSha256 (scopeExecutionGraphs scope)))
      graphs = [graph | (sha,graph) <- Map.toAscList graphMap, sha `Set.member` kept]
  if executionSourceGraphsFit graphs && Map.size references <= 4096
    then case scopeInputs scope of
      AdmittedScopeInputs order inputs roots census (Just (CapturedScopeInputs captured decoder)) ->
        let existing = Set.fromList (map executionGraphSha256 (scopeExecutionGraphs scope))
            newlyRetained = [executionGraphBody graph | graph <- graphs
              , executionGraphSha256 graph `Set.notMember` existing]
        in pure $ (\next -> scope
          { ownedScopeExecutionGraphs=graphs,ownedScopeExecutionOwners=Map.elems retainedReferences
          , scopeInputs=AdmittedScopeInputs order (bindCapturedProofs next inputs) roots census
              (Just (CapturedScopeInputs next decoder)) })
          <$> retainRequestEncodedBytes newlyRetained captured
      _ -> Left (ExecutionSourceConflicting ("","missing request input custody"))
    else pure Nothing
  where
    insertGraph selected graph = do
      unless (executionGraphProducer graph == scopeProducerSha256 scope)
        (Left (ExecutionSourceConflicting ("",executionGraphSha256 graph)))
      case Map.lookup (executionGraphSha256 graph) selected of
        Nothing -> Right (Map.insert (executionGraphSha256 graph) graph selected)
        Just previous | executionGraphBytes previous == executionGraphBytes graph -> Right selected
        _ -> Left (ExecutionSourceConflicting ("",executionGraphSha256 graph))
    insertReference selected reference =
      let key = executionIdentityKey (executionRefIdentity reference)
      in case Map.lookup key selected of
        Nothing -> Right (Map.insert key reference selected)
        Just previous | previous == reference -> Right selected
        _ -> Left (ExecutionSourceConflicting key)
    validateReference graphs reference = do
      let originalIdentity = executionRefIdentity reference
          key = executionIdentityKey originalIdentity
          matched product' = (originalUnit product',originalModule product') == key
            && originalVersion product' == executionVersion originalIdentity
            && originalIfaceSha256 product' == executionIfaceSha256 originalIdentity
            && originalProductSha256 product' == executionNativeSha256 originalIdentity
      unless (any matched (scopeProducts scope)
          && any (\(iface,_,_) -> (exactUnit iface,exactModule iface) == key
            && exactSha256 iface == executionIfaceSha256 originalIdentity) (scopeInterfaces scope))
        (Left (ExecutionSourceConflicting key))
      graph <- maybe (Left (ExecutionSourceMissing key)) Right
        (Map.lookup (executionRefGraph reference) graphs)
      unless (executionGraphProducer graph == scopeProducerSha256 scope
          && any ((== originalIdentity) . executionOwnerIdentity) (executionGraphOwners graph))
        (Left (ExecutionSourceConflicting key))
      _ <- executionSourceOriginalNode (Map.elems graphs) originalIdentity (executionRefGraph reference)
      pure ()
    retainGraph graphs selected (originalIdentity,sha)
      | (originalIdentity,sha) `Set.member` selected = Right selected
      | otherwise = do
          let key = executionIdentityKey originalIdentity
          graph <- maybe (Left (ExecutionSourceMissing key)) Right (Map.lookup sha graphs)
          unless (executionGraphProducer graph == scopeProducerSha256 scope)
            (Left (ExecutionSourceConflicting key))
          foldM (retainGraph graphs) (Set.insert (originalIdentity,sha) selected)
            [(originalIdentity,original) | graphOwner <- executionGraphOwners graph
              , executionOwnerIdentity graphOwner == originalIdentity
              , Just original <- [executionOwnerOriginalGraph graphOwner]]

scopeExecutionNativeOwners :: ExactScope -> [ExecutionSourceIdentity]
scopeExecutionNativeOwners scope =
  [ExecutionSourceIdentity (originalUnit product') (originalModule product')
    (originalVersion product') (originalIfaceSha256 product') (originalProductSha256 product')
  | product' <- scopeProducts scope
  , any (\(iface,_,_) -> (exactUnit iface,exactModule iface) == (originalUnit product',originalModule product')
      && exactSha256 iface == originalIfaceSha256 product') (scopeInterfaces scope)]

-- Current source-import authority is separate from retained native ownership.
-- Each row binds one admitted canonical certificate to its current source bytes.
data SourceSelectedOriginals = SourceSelectedOriginals
  { selectedOriginalRows :: [((String,String),String,String,String)]
  , selectedOriginalEvidence :: DependencyEvidence
  }

-- Both receipts preserve the current claims. Exact compilation embeds its
-- physical evidence. A live World separately delivers the slot-relative body.
encodeSourceSelectedOriginals :: Maybe SourceSelectedOriginals -> E.Encoding
encodeSourceSelectedOriginals Nothing = E.encodeListLen 2 <> E.encodeListLen 0 <> E.encodeNull
encodeSourceSelectedOriginals (Just selected) = encodeSelectionClaims selected
  <> E.encodeString (TE.decodeUtf8 (encodeDependencyEvidence (selectedOriginalEvidence selected)))

encodeSelectionClaims :: SourceSelectedOriginals -> E.Encoding
encodeSelectionClaims selected = E.encodeListLen 2
  <> E.encodeListLen (fromIntegral (length (selectedOriginalRows selected)))
  <> foldMap (\((unit,name),certificate,interfaceSha,sourceSha) -> E.encodeListLen 5
      <> text unit <> text name <> text certificate <> text interfaceSha <> text sourceSha) (selectedOriginalRows selected)
  where text = E.encodeString . T.pack

writeWorldSourceSelection :: Maybe ExactInputOwner -> FileOffer -> FilePath -> BS.ByteString -> [FilePath]
  -> Maybe SourceSelectedOriginals -> IO (E.Encoding,Maybe (FilePath,DeliveredArtifact))
writeWorldSourceSelection _ _ _ _ _ Nothing = pure (encodeSourceSelectedOriginals Nothing,Nothing)
writeWorldSourceSelection owner offers directory domain aliases (Just selected) = do
  when (null (selectedOriginalRows selected)) (fail "World source selection lacks claims")
  timing <- readTimingEnabled
  let reuse key fresh = do
        result@(hit,_) <- reuseEncoding heldSelection (\entry held -> held {heldSelection=Just entry})
          dependencyCharge owner key fresh
        emitCount timing "world_selected_evidence_reused" (if hit then 1 else 0)
        pure result
  (descriptor,output) <- writeWorldSelectedEvidence reuse offers directory domain aliases
    (selectedOriginalEvidence selected)
  pure (encodeSelectionClaims selected <> descriptor,Just output)

-- Selected source bytes and the ordered negative lookups are independent
-- obligations. Recheck both against the current filesystem at each boundary.
revalidateSourceSelectedOriginals :: SourceSelectedOriginals -> IO Bool
revalidateSourceSelectedOriginals selected = do
  let evidence = selectedOriginalEvidence selected
  unchanged <- revalidateDependencySources (dependencySources evidence)
  absent <- revalidateDependencyResolutions (dependencyResolutions evidence)
  pure (unchanged && absent)

instance Eq SourceSelectedOriginals where
  left == right = selectedOriginalRows left == selectedOriginalRows right
    && selectedOriginalEvidence left == selectedOriginalEvidence right

instance Show SourceSelectedOriginals where
  show selected = "SourceSelectedOriginals " ++ show (selectedOriginalRows selected)

extendSourceSelectedOriginals :: Maybe SourceSelectedOriginals -> ExactScope -> Either String ExactScope
extendSourceSelectedOriginals Nothing scope = Right scope
extendSourceSelectedOriginals (Just selected) scope = do
  let rows = selectedOriginalRows selected
      selectedKeys = Set.fromList [key | (key,_,_,_) <- rows]
      nodes = dependencyModules (selectedOriginalEvidence selected)
      byKey = Map.fromList [((dependencyModuleUnit node,dependencyModuleName node),node) | node <- nodes]
      available = Map.fromList [((exactUnit artifact,exactModule artifact),artifact) | (artifact,_,_) <- scopeInterfaces scope]
      existing = Map.fromList (scopeLexical scope)
      adjacency node = Set.toAscList (Set.fromList
        [(dependencyModuleUnit node,dependencyImportName edge)
        | edge <- dependencyModuleImports node, dependencyImportSelected edge /= Nothing])
  unless (length rows == Set.size selectedKeys && Map.keysSet byKey == selectedKeys)
    (Left "source selection owner rows differ from their matched sources")
  lexical <- forM rows $ \(key,certificate,interfaceSha,sourceSha) -> do
    artifact <- maybe (Left "source-selected original lacks exact interface") Right (Map.lookup key available)
    proof <- case Map.lookup key (scopeInterfaceEvidence scope) of
      Just (ModuleInterfaceEvidence canonical) | isSourceOriginal (canonicalOrigin canonical) -> Right canonical
      _ -> Left "source-selected original lacks canonical source origin"
    unless (exactSha256 artifact == interfaceSha
        && canonicalCertificateSha256 proof == certificate
        && canonicalSourceSha256 proof == sourceSha
        && not ("Tidepool.Session." `isPrefixOf` snd key))
      (Left "source-selected original has another canonical owner")
    node <- maybe (Left "source-selected original lacks source adjacency") Right (Map.lookup key byKey)
    let imports = adjacency node
    unless (all (`Set.member` Set.union selectedKeys (Map.keysSet existing)) imports)
      (Left "source-selected adjacency leaves its admitted source graph")
    forM_ (Map.lookup key existing) $ \old -> unless (old == imports)
      (Left "source-selected original changed inherited lexical adjacency")
    pure (key,imports)
  pure scope
    { ownedScopeLexical=Map.toAscList (Map.union (Map.fromList lexical) existing)
    , ownedScopeSourceSelectedOwners=Set.union selectedKeys (scopeSourceSelectedOwners scope) }

scopeValueInterfaces :: ExactScope -> [ExactIfaceArtifact]
scopeValueInterfaces scope = case scopePurpose scope of
  NoCheckedPurpose -> []
  ExactInspectionPurpose values _ -> values
  ExactReloadInspectionPurpose values _ -> values
  ExactActivationPreviewPurpose _ _ -> []

-- The exact scope separates the bounded metadata envelope from the independently
-- bounded original graph bytes. The request hash seals each path and digest.
readExactScope :: FilePath -> IO (Either String ExactScope)
readExactScope path = do
  result <- newExactInputOwner >>= \owner -> readExactScopeWithOwner owner path
  case result of
    Left reason -> pure (Left reason)
    Right scope -> case scopeCapturedInputs scope of
      Nothing -> pure (Left "exact scope lacks its captured input owner")
      Just captured -> do
        -- This scope owns the decoder; no inactive universe retains it.
        -- Its live reads may share decoded facts even without retained images.
        decoder <- newRequestIfaceDecoder
        pure (Right (retainCapturedInputsUsing captured decoder scope))

readExactScopeWithOwner :: ExactInputOwner -> FilePath -> IO (Either String ExactScope)
readExactScopeWithOwner (ExactInputOwner retentionLimit state) path = do
  summary <- readSummaryTimingEnabled
  counts <- newIORef (Map.fromList [("original_inputs." ++ kind ++ suffix,0)
    | kind <- ["certificate","packages","census","graph"], suffix <- [".hits",".misses"]])
  timing <- readTimingEnabled
  (result,decodedCount) <- mask $ \restore ->
    modifyMVarMasked state $ \previous@(RetainedOriginalInputs (OriginalImages retained available _) decoder (DecodedOriginalFacts certificates packages native graphs) reservation@(WorldReservation worldBytes bodies) donors) -> do
    captured <- try (restore $ do
      certificatesState <- newIORef certificates
      packagesState <- newIORef packages
      nativeState <- newIORef native
      graphsState <- newIORef graphs
      withValidationTiming summary "original_inputs" "scope_acquisition" (Map.toList <$> readIORef counts) $
       timeDetailPhase timing "exact_scope" "read" $ do
        acquisition <- try (do
          unless (isAbsolute path) (fail "exact scope path must be absolute")
          ((bytes,(offered,descriptors,interfaceEvidence,nativeDescriptors,acquisition,resolutions,historicalDescriptors)),envelope) <-
            captureRequestInputs Nothing $ \readInput -> do
              bytes <- readInput path (4 * 1024 * 1024)
              decoded <- timeDetailPhase timing "exact_scope" "decode" $ case deserialiseFromBytes decodeScope (BL.fromStrict bytes) of
                Left failure -> fail (show failure)
                Right (remaining,result)
                  | BL.null remaining -> pure result
                  | otherwise -> fail "exact scope has trailing bytes"
              pure (bytes,decoded)
          let images = case acquisition of FreshFiles -> []; ContinueOwnedOriginals values -> values
              imageReferences = [reference | OriginalInputImage _ _ _ parts <- images, (_,reference) <- parts]
          case acquisition of
            FreshFiles -> pure ()
            ContinueOwnedOriginals _ -> validateOwnedInputImages offered descriptors interfaceEvidence nativeDescriptors historicalDescriptors images
          base <- case acquisition of
            FreshFiles -> pure envelope
            ContinueOwnedOriginals _ -> do
              selected <- continueWithRetainedBodies bodies available imageReferences
              either fail pure (mergeRequestInputs selected [envelope])
          let captureOriginals = case acquisition of
                FreshFiles -> captureRequestInputTokens (Just base)
                ContinueOwnedOriginals _ -> withCapturedRequestInputTokens base
          (scope, originals) <- captureOriginals $ \readToken -> do
           let readInput artifact bound = artifactBytes <$> readToken artifact bound
               readVerified artifact bound sha = do
                 token <- readToken artifact bound
                 unless (artifactSha256 token == sha) (fail "exact input differs from its selected seal")
                 pure (artifactBytes token)
           graphs <- readExecutionSourceGraphsWithFacts (\sha artifact -> do
             token <- readToken artifact (64 * 1024 * 1024)
             either fail pure (checkArtifactSeal sha token)
             memoOriginalFact counts timing "original_inputs.graph" graphsState sha
               (either fail pure (decodeExecutionSourceBody token))) path descriptors
           let OfferedScope producer semantic rows lexical products references purpose types published = offered
           forM_ rows $ \(iface,packages,_) -> do
             _ <- readInput (exactPath iface) (32 * 1024 * 1024)
             _ <- readInput packages (4 * 1024 * 1024)
             pure ()
           let certificateFacts descriptor = do
                 let artifact = descriptorCertificatePath descriptor
                     sha = descriptorCertificateSha256 descriptor
                 payload <- readVerified artifact (4 * 1024 * 1024) sha
                 memoOriginalFact counts timing "original_inputs.certificate" certificatesState sha
                   (decodeCertificateBytes payload)
           evidence <- validateInterfaceEvidenceUsing readVerified certificateFacts producer rows interfaceEvidence
           forM_ (Map.elems evidence) $ \entry -> case entry of
             ModuleInterfaceEvidence proof -> forM_ (canonicalCoreArtifact proof) $ \core -> do
               _ <- readVerified (canonicalCorePath core) (32 * 1024 * 1024) (canonicalCoreSha256 core)
               pure ()
             _ -> pure ()
           forM_ products $ \product -> do
             _ <- readVerified (originalProductPath product) (64 * 1024 * 1024) (originalProductSha256 product)
             pure ()
           let readCensus artifact sha = do
                 token <- readToken artifact (32 * 1024 * 1024)
                 either fail pure (checkArtifactSeal sha token)
                 memoOriginalFact counts timing "original_inputs.census" nativeState sha
                   (decodeOriginalNativeCensusBody sha token)
           census <- admitOriginalCensusUsing readCensus producer evidence nativeDescriptors
           history <- admitHistoricalGroups readCensus evidence historicalDescriptors
           matches <- either fail pure (admitNativeDependencies census history resolutions)
           let historical = [(nativeCensusOwner source,groups) | (_,(source,groups)) <- history]
           selectedProducts <- selectedCensusProducts nativeDescriptors census
           roots <- extendAdmittedPackageImportsWithFacts observationPackageSource (\(iface,artifact,sha) -> do
             payload <- readVerified artifact (4 * 1024 * 1024) sha
             _ <- readVerified (exactPath iface) (32 * 1024 * 1024) (exactSha256 iface)
             Right <$> memoOriginalFact counts timing "original_inputs.packages" packagesState
               (sha,exactUnit iface,exactModule iface,exactSha256 iface)
               (decodeCapturedPackageImportsWithTiming iface payload >>= either fail pure)) emptyAdmittedPackageImports rows >>= either fail pure
           let AdmittedScopeInputs order admitted _ _ _ = makeScopeInputs rows evidence roots
               inputs = AdmittedScopeInputs order admitted roots census Nothing
               sha = digest bytes
               scope = ExactScope path sha producer semantic inputs lexical selectedProducts historical matches graphs references
                 purpose types Set.empty (Set.fromList (map fst published)) (Set.fromList (concatMap snd published))
           case acquisition of
             FreshFiles -> forM_ (scopeValueInterfaces scope) $ \iface -> do
               _ <- readVerified (exactPath iface) (32 * 1024 * 1024) (exactSha256 iface)
               pure ()
             ContinueOwnedOriginals _ -> pure ()
           validateInputClosure producer inputs (map scopeOriginalProduct selectedProducts)
           forM_ (map fst published ++ concatMap snd published) $ \owner -> case Map.lookup owner evidence of
             Just (ModuleInterfaceEvidence proof) | isSourceOriginal (canonicalOrigin proof) -> pure ()
             _ -> fail "published original lacks its canonical source owner"
           validatePreviewOriginalTarget scope evidence
           validateExecutionSources scope graphs
           when timing $ do
             _ <- evaluate (length sha)
             emitCount timing ("hash_bytes.scope_metadata." ++ sha) (fromIntegral (BS.length bytes))
           pure scope
          admittedInputs <- case acquisition of
            FreshFiles -> pure originals
            ContinueOwnedOriginals _ -> either fail pure (bindCapturedPurposeValues scope originals)
          let complete = retainCapturedInputsUsing admittedInputs decoder scope
          additions <- forM images $ \(OriginalInputImage _ _ key parts) -> do
            content <- either fail pure (selectedOriginalContent (map snd parts) originals)
            pure (key,content)
          let keys = Set.fromList (map fst additions)
              candidates = additions ++ filter ((`Set.notMember` keys) . fst) retained
              unionContent entries = foldl (\content (_,more) -> mergeCapturedOriginalContent content more)
                emptyCapturedOriginalContent entries
              settled@(OriginalImages chosen retainedContent extra) =
                selectRetainedOriginalInputs retentionLimit reservation candidates
              bytesRetained = capturedOriginalContentBytes retainedContent
              bytesBefore = capturedOriginalContentBytes (unionContent candidates)
              settledDonors@(RowEntries _ donorBytes _ _ _ _) = trimRows (retentionLimit - worldBytes - extra) donors
          emitCount timing "original_inputs.retained_encoded_bytes" bytesRetained
          emitCount timing "original_inputs.evicted_encoded_bytes" (bytesBefore - bytesRetained)
          emitCount timing "original_inputs.live_request_encoded_bytes" (requestInputBytes originals)
          emitCount timing "original_inputs.receiving_images" (fromIntegral (length images))
          emitCount timing "original_inputs.receiving_encoded_bytes" (capturedOriginalContentBytes (unionContent additions))
          emitCount timing "original_inputs.world_reserved_bytes" worldBytes
          emitCount timing "original_inputs.world_shared_encoded_bytes" (bytesRetained - extra)
          emitCount timing "original_inputs.shared_optional_charged_bytes" (extra + worldBytes + donorBytes)
          let seals = Set.map fst (capturedOriginalContentKeys retainedContent)
          certificateFacts <- Map.restrictKeys <$> readIORef certificatesState <*> pure seals
          packageFacts <- Map.filterWithKey (\(sha,_,_,_) _ -> sha `Set.member` seals) <$> readIORef packagesState
          nativeFacts <- Map.restrictKeys <$> readIORef nativeState <*> pure seals
          graphFacts <- Map.restrictKeys <$> readIORef graphsState <*> pure seals
          emitCount timing "original_inputs.decoded_content_facts" (fromIntegral
            (Map.size certificateFacts + Map.size packageFacts + Map.size nativeFacts + Map.size graphFacts))
          let next = RetainedOriginalInputs settled decoder
                (DecodedOriginalFacts certificateFacts packageFacts nativeFacts graphFacts) reservation
                settledDonors
              staged = (seals,complete,next)
          -- Force the candidate's retention metadata while cancellation and all
          -- acquisition/timing failures still restore the previous owner.
          _ <- evaluate (Set.size seals + length chosen + Map.size certificateFacts
            + Map.size packageFacts + Map.size nativeFacts + Map.size graphFacts)
          _ <- evaluate extra
          _ <- evaluate complete
          _ <- evaluate next
          evaluate staged)
          :: IO (Either IOException (Set.Set String,ExactScope,RetainedOriginalInputs))
        pure (either (Left . show) Right acquisition))
          :: IO (Either IOException (Either String (Set.Set String,ExactScope,RetainedOriginalInputs)))
    case captured of
      Left failure -> pure (previous,(Left (show failure),Nothing))
      Right (Left reason) -> pure (previous,(Left reason,Nothing))
      Right (Right (seals,scope,next)) -> do
        -- The outer slot is empty and this callback is masked. The inner lock
        -- can be interrupted before pruning; after it commits, only the outer
        -- nonblocking publication remains. No fallible observer can roll back
        -- raw custody while leaving the shared decoder's policy advanced.
        ready <- evaluate (Right scope)
        count <- pruneRequestIfaceDecoder seals decoder
        pure (next,(ready,Just count))
  -- Observation follows publication, so an observer failure cannot roll back
  -- either half of the already committed owner state.
  forM_ decodedCount (emitCount timing "original_inputs.decoded_interfaces" . fromIntegral)
  pure result

-- Protected value paths and materialized transport paths can differ. Their
-- typed owner and seal select already captured bytes, never a filesystem read.
bindCapturedPurposeValues :: ExactScope -> RequestOriginalInputs -> Either String RequestOriginalInputs
bindCapturedPurposeValues scope inputs = do
  let AdmittedScopeInputs _ admitted _ _ _ = scopeInputs scope
  aliases <- forM (scopeValueInterfaces scope) $ \value -> do
    let owner = (exactUnit value,exactModule value)
    case Map.lookup owner admitted of
      Just (ScopeInterfaceInput (iface,_,_) CheckedValueEvidence)
        | exactSha256 iface == exactSha256 value ->
            Right (exactPath value,exactPath iface,exactSha256 value)
      _ -> Left "checked purpose value differs from its captured value interface owner"
  aliasRequestInputs aliases inputs

validatePreviewOriginalTarget :: ExactScope -> Map.Map (String,String) ExactInterfaceEvidence -> IO ()
validatePreviewOriginalTarget scope evidence = forM_ (scopeActivationPreview scope) $ \admission -> do
  let captured = Map.fromList [((exactUnit iface,exactModule iface),exactSha256 iface)
        | (iface,_,_) <- scopeInterfaces scope]
  forM_ (previewOriginalInterfaces admission) $ \iface ->
    unless (Map.lookup (templateInterfaceUnit iface,templateInterfaceModule iface) captured
        == Just (templateInterfaceSha256 iface))
      (fail "activation preview original interface differs from its graph seal")
  case previewOriginalTarget admission of
    InterfacePreviewTarget target -> case Map.lookup target evidence of
      Just ModuleInterfaceEvidence{} -> pure ()
      _ -> fail "activation preview original target lacks canonical module authority"
    PrivatePreviewTarget target _ _ orphans families -> do
      when (Map.member target captured)
        (fail "activation preview private target conflicts with a captured interface")
      unless (all (\key -> fst key /= "main" || Map.member key captured) (orphans ++ families))
        (fail "activation preview private HOME witness is not retained")

-- A bounded read also closes the stat/read growth race without allocating an
-- unbounded input.
readBoundedFile :: FilePath -> Int -> IO BS.ByteString
readBoundedFile path limit = do
  bytes <- readFileAtMost path (limit + 1)
  when (BS.length bytes > limit) (fail "exact scope artifact exceeds its byte bound")
  pure bytes

validateExecutionSources :: ExactScope -> [ExecutionSourceGraph] -> IO ()
validateExecutionSources scope graphs = do
  forM_ graphs $ \graph -> unless (executionGraphProducer graph == scopeProducerSha256 scope)
    (fail "original execution graph has another compiler producer")
  forM_ (scopeExecutionOwners scope) $ \reference -> do
    let original = executionRefIdentity reference
        matchingProduct product' = originalUnit product' == executionUnit original
          && originalModule product' == executionModule original
          && originalVersion product' == executionVersion original
          && originalIfaceSha256 product' == executionIfaceSha256 original
          && originalProductSha256 product' == executionNativeSha256 original
        matchingGraph graph = executionGraphSha256 graph == executionRefGraph reference
          && any ((== original) . executionOwnerIdentity) (executionGraphOwners graph)
    unless (any matchingProduct (scopeProducts scope) && any matchingGraph graphs)
      (fail "original execution reference leaves its admitted native owner")

-- Validate canonical certificates before any interface hydration. The complete
-- home-unit census is producer evidence, not a classification inferred from the
-- retained subset. Core bytes are decoded only by their demanding recovery owner.
validateInterfaceEvidenceWith :: RequestInputReader -> String -> [InterfaceRow]
  -> [(InterfaceOwner,ParsedInterfaceEvidence)] -> IO (Map.Map InterfaceOwner ExactInterfaceEvidence)
validateInterfaceEvidenceWith readInput = validateInterfaceEvidenceUsing (verifyInputWith readInput) (readCertificateWith readInput)

validateInterfaceEvidenceUsing :: VerifiedInputReader
  -> (CanonicalInterfaceDescriptor -> IO CanonicalModuleCertificate) -> String -> [InterfaceRow]
  -> [(InterfaceOwner,ParsedInterfaceEvidence)] -> IO (Map.Map InterfaceOwner ExactInterfaceEvidence)
validateInterfaceEvidenceUsing verifiedInput readCertificate producer rows offered = do
  proofs <- validateCanonicalInterfacesUsing (validateCanonicalRowUsing verifiedInput readCertificate producer) rows Map.empty
    [(key,descriptor) | (key,ParsedModuleEvidence descriptor) <- offered]
  let evidence = Map.fromList [(key,case value of
        ParsedModuleEvidence _ -> ModuleInterfaceEvidence (proofs Map.! key)
        ParsedJoinEvidence -> LexicalJoinEvidence
        ParsedValueEvidence -> CheckedValueEvidence) | (key,value) <- offered]
  unless (Map.keysSet evidence == Set.fromList (map rowOwner rows))
    (fail "exact interface evidence is incomplete")
  pure evidence

-- Canonical certificates come from actual local compiler captures. The World
-- owner supplies the producer, inherited interfaces and completed import facts.
captureSourceOriginals
  :: FileOffer -> String -> [(ExactIfaceArtifact,FilePath,String)]
  -> [(ExactIfaceArtifact,FilePath,String)] -> Map.Map (String,String) String
  -> [((String,String,Bool),[(DependencyQualifier,String,Bool,String)])]
  -> (String,String) -> FinalizedModuleArtifacts -> DependencyEvidence
  -> IO (Map.Map InterfaceOwner CanonicalInterfaceProof,[(FilePath,DeliveredArtifact)])
captureSourceOriginals fileOffer producer inherited additional inputSeals exactImports target finalized evidence = do
  let local = Map.delete target (finalizedLocalAdmissions finalized)
      -- Declaration products retain their actual local interfaces and seals;
      -- their native issuer, rather than source certification, owns the product.
      admissions = Map.filterWithKey (\(_,name) _ -> case parseSessionModule name of
        Just (SessionModule LibMod _) -> False
        _ -> True) local
      rows = map localFinalizedInterface (Map.elems local) ++ additional
      keyOf (artifact,_,_) = (exactUnit artifact,exactModule artifact)
  interfaces <- foldM (\selected row -> case filter ((== keyOf row) . keyOf) selected of
      [] -> pure (row:selected)
      [old] | let (oldIface,_,oldPackage) = old
                  (iface,_,package) = row
               in exactSha256 oldIface == exactSha256 iface
                 && exactRequirements oldIface == exactRequirements iface
                 && oldPackage == package -> pure selected
      _ -> fail "captured source original conflicts with an admitted interface") inherited rows
  issued <- forM (Map.toAscList admissions) $ \(key,admission) -> do
    either fail pure =<< revalidateLocalFinalizedAdmission admission
    unless (not (isReservedSessionModuleName (snd key)))
      (fail "source original capture uses a reserved native/session owner")
    node <- case [node | node <- dependencyModules evidence
        , (dependencyModuleUnit node,dependencyModuleName node) == key
        , not (dependencyModuleBoot node)] of
      [node] -> pure node
      _ -> fail "captured source original lacks its original import receipt"
    unless ([dependencySourceSha256 source | source <- dependencySources evidence
        , dependencySourcePath source == dependencyModuleSource node]
        == [localFinalizedSourceSha256 admission])
      (fail "captured source original import receipt differs from its consumed source")
    imports <- either fail pure (originalSourceImports exactImports evidence key)
    let (iface,packages,packageSha) = localFinalizedInterface admission
        core = localFinalizedCore admission
        certificate = CanonicalModuleCertificate
          producer (localFinalizedHomeUnits admission) key
          (localFinalizedSourceSha256 admission) (exactSha256 iface) packageSha (snd <$> core)
          (localFinalizedRequirements admission) (SourceOriginal imports)
        body = captureArtifactBytes (toStrictByteString (encodeCanonicalModuleCertificate certificate))
        seal = artifactSha256 body
        path = takeDirectory (exactPath iface) </> seal ++ ".finalized.certificate.cbor"
        descriptor = CanonicalInterfaceDescriptor path seal
          (uncurry CanonicalCoreArtifact <$> core) (ScopeInterface SourceOriginalRole)
        captures = [(path,body),(exactPath iface,localFinalizedInterfaceBody admission)
          ,(packages,localFinalizedPackageBody admission)]
          ++ [(corePath,token) | Just (corePath,_) <- [core], Just token <- [localFinalizedCoreBody admission]]
    validateIssuedCertificate certificate
    unless (BS.length (artifactBytes body) <= 4 * 1024 * 1024)
      (fail "source original certificate exceeds its input bound")
    pure ((key,(descriptor,certificate)),captures)
  -- A World stage may transfer finalized payloads by reference. Authenticate
  -- the compiler captures here and carry them into later stages. Physical
  -- outputs still have their independent seal check before publication.
  let bodies = Map.fromList (concatMap snd issued)
      verified path bound expected = case Map.lookup path bodies of
        Nothing -> verifyInputWith readBoundedFile path bound expected
        Just body -> do
          unless (artifactSha256 body == expected && BS.length (artifactBytes body) <= bound)
            (fail "source original differs from its captured payload")
          pure (artifactBytes body)
      retain proof = let (iface,packages,_) = canonicalInterfaceInput proof
        in if Map.member (exactPath iface) bodies && Map.member packages bodies
          then bindCanonicalBodies bodies proof
          else proof
  proofs <- validateCanonicalInterfacesUsing (validateCanonicalRow verified producer)
    interfaces inputSeals (map fst issued)
  let retained = Map.map retain proofs
  outputs <- forM (Map.elems retained) $ \proof -> do
    let path = canonicalCertificatePath proof
        -- An equivalent inherited interface may have different input paths.
        -- A descriptor-only proof still needs its certificate on disk.
        offer = case proofInputCustody proof of
          CapturedCanonicalInputs _ -> fileOffer
          DescriptorInputs -> mempty
    body <- maybe (fail "missing issued certificate body") pure (Map.lookup path bodies)
    either fail pure (checkArtifactSeal (canonicalCertificateSha256 proof) body)
    output <- deliverArtifact offer body (BS.writeFile path (artifactBytes body))
    pure (path,output)
  pure (retained,outputs)

originalSourceImports
  :: [((String,String,Bool),[(DependencyQualifier,String,Bool,String)])]
  -> DependencyEvidence -> (String,String) -> Either String [CanonicalSourceImport]
originalSourceImports exactImports evidence key = do
  node <- case [node | node <- dependencyModules evidence
      , (dependencyModuleUnit node,dependencyModuleName node) == key
      , not (dependencyModuleBoot node)] of
    [node] -> Right node
    _ -> Left "captured source original lacks its original import receipt"
  ordinary <- forM (dependencyModuleImports node) $ \edge -> do
    home <- case dependencyImportSelected edge of
      Nothing -> Right Nothing
      Just path -> case [dependencyModuleUnit child | child <- dependencyModules evidence
          , dependencyModuleName child == dependencyImportName edge
          , dependencyModuleBoot child == dependencyImportBoot edge
          , dependencyModuleSource child == path] of
        [unit] -> Right (Just unit)
        _ -> Left "captured source import has no unique original home owner"
    pure (dependencyImportQualifier edge,dependencyImportName edge,dependencyImportBoot edge,home)
  let exact = [(qualifier,name,boot,Just unit)
        | ((ownerUnit,ownerName,False),edges) <- exactImports
        , (ownerUnit,ownerName) == key
        , (qualifier,name,boot,unit) <- edges]
      importKey (qualifier,name,boot,_) = (qualifier,name,boot)
  Map.elems <$> foldM (\selected row -> case Map.lookup (importKey row) selected of
      Nothing -> Right (Map.insert (importKey row) row selected)
      Just old | old == row -> Right selected
      _ -> Left "captured source original has conflicting original import owners")
    Map.empty (ordinary ++ exact)

-- Candidate descriptors are optional cache suggestions until this same owner
-- validates them against the complete selected interface closure.
validateCanonicalInterfaceProof
  :: ExactScope -> (String,String) -> FilePath -> String -> Maybe (FilePath,String)
  -> IO (Either String CanonicalInterfaceProof)
validateCanonicalInterfaceProof scope =
  validateCanonicalProof (scopeProducerSha256 scope) (scopeInterfaces scope)

validateCanonicalProof
  :: String -> [(ExactIfaceArtifact,FilePath,String)] -> (String,String)
  -> FilePath -> String -> Maybe (FilePath,String)
  -> IO (Either String CanonicalInterfaceProof)
validateCanonicalProof producer interfaces key certificatePath certificateSha core = do
  result <- try (do
    unless (isCanonicalDigest producer && isAbsolute certificatePath && isCanonicalDigest certificateSha
        && maybe True (\(path,seal) -> isAbsolute path && isCanonicalDigest seal) core)
      (fail "invalid canonical interface descriptor")
    proofs <- validateCanonicalInterfaces producer interfaces [(key, CanonicalInterfaceDescriptor
      certificatePath certificateSha (uncurry CanonicalCoreArtifact <$> core) CandidateCarrier)]
    maybe (fail "canonical proof has no selected owner") pure (Map.lookup key proofs))
    :: IO (Either IOException CanonicalInterfaceProof)
  pure (either (Left . show) Right result)

-- The expected producer is admitted request configuration, never the offered
-- producer field alone. Missing closure owners decline this cache suggestion.
validateCandidateCanonicalInterfaceProof
  :: String -> [(ExactIfaceArtifact,FilePath,String)] -> ModuleCandidate
  -> IO (Either String CanonicalInterfaceProof)
validateCandidateCanonicalInterfaceProof producer interfaces candidate = do
  let descriptor = candidateModuleInterface candidate
      key = (candidateUnit candidate,candidateModule candidate)
  case [(iface,packageSha) | (iface,_,packageSha) <- interfaces
      , (exactUnit iface,exactModule iface) == key] of
    [(iface,packageSha)]
      | exactSha256 iface == candidateInterfaceSha256 candidate
      , packageSha == candidatePackageImportsSha256 candidate
      , Set.fromList (exactRequirements iface) == Set.fromList (candidateInterfaceRequirements candidate) -> do
          result <- try (do
            let verified path bound sha = case candidateInputCustody candidate of
                  Nothing -> verifyInputWith readBoundedFile path bound sha
                  Just custody -> do
                    token <- capturedRequestInputToken custody path sha
                    unless (BS.length (artifactBytes token) <= bound) (fail "candidate captured artifact exceeds bound")
                    pure (artifactBytes token)
                certificate descriptor' = verified (descriptorCertificatePath descriptor') (4*1024*1024)
                  (descriptorCertificateSha256 descriptor') >>= decodeCertificateBytes
            proofs <- validateCanonicalInterfacesUsing (validateCanonicalRowUsing verified certificate producer) interfaces Map.empty
              [(key,CanonicalInterfaceDescriptor (candidateCertificatePath descriptor)
                (candidateCertificateSha256 descriptor) (Just (uncurry CanonicalCoreArtifact (candidateCoreDescriptor descriptor))) CandidateCarrier)]
            proof <- maybe (fail "candidate canonical owner disappeared") pure (Map.lookup key proofs)
            pure proof)
            :: IO (Either IOException CanonicalInterfaceProof)
          pure $ either (Left . show) Right result >>= \proof -> do
            unless (candidateProducerSha256 candidate == producer
                && canonicalSourceSha256 proof == candidateSourceSha256 candidate
                && Map.keys (canonicalRequirements proof) == candidateInterfaceRequirements candidate)
              (Left "candidate canonical proof differs from source, producer or requirements")
            let complete = proof
                  {proofNativeInput=Just (candidateProductPath candidate,candidateProductSha256 candidate)
                  ,proofExecutionGraphs=maybe [] fst (candidateExecutionSources candidate)}
            pure (maybe complete (\custody -> bindCanonicalProofInputs custody complete) (candidateInputCustody candidate))
    _ -> pure (Left "candidate canonical proof lacks its selected exact interface")

data CandidateNativeCensusFailure
  = CandidateNativeCensusUnreadable String
  | CandidateNativeCensusPartial
  | CandidateNativeCensusOwnerMismatch
  | CandidateNativeCensusCanonicalMismatch
  | CandidateNativeCensusGroupsMismatch
  | CandidateNativeCensusOriginalBinding Word Word SymbolIdentity
  deriving (Eq, Show)

-- The descriptor transports provenance. Only this comparison with the actual
-- canonical/native owner promotes its immutable census into candidate facts.
validateCandidateNativeCensus :: CanonicalInterfaceProof -> ModuleCandidate
  -> IO (Either CandidateNativeCensusFailure OriginalNativeCensus)
validateCandidateNativeCensus proof candidate = do
  captured <- try (case candidateInputCustody candidate of
    Nothing -> Native.readOriginalNativeCensus path seal
    Just custody -> capturedRequestInputToken custody path seal >>= decodeOriginalNativeCensusBody seal)
    :: IO (Either IOException OriginalNativeCensus)
  pure $ do
    census <- either (Left . CandidateNativeCensusUnreadable . show) Right captured
    -- Candidates replace a complete source module. A fragment stays a
    -- fragment even when it happens to contain every visible ordinal.
    unless (Native.nativeCensusIsComplete census) (Left CandidateNativeCensusPartial)
    unless (nativeCensusOwner census == (candidateUnit candidate,candidateModule candidate,
      candidateModuleVersion candidate,candidateInterfaceSha256 candidate,candidateProductSha256 candidate))
      (Left CandidateNativeCensusOwnerMismatch)
    unless (nativeCensusCanonicalCertificate census == Just (canonicalCertificateSha256 proof)
      && nativeCensusRequirements census == canonicalRequirements proof)
      (Left CandidateNativeCensusCanonicalMismatch)
    let observed = nativeCensusGroupObservations census
    forM_ observed $ \group -> forM_ (zip [0..] (Native.nativeGroupGlobals group)) $ \(index,global) ->
      case Native.nativeGlobalImport global of
        Native.NativeOriginalBindingImport{} -> Left (CandidateNativeCensusOriginalBinding
          (Native.nativeGroupOrdinal group) index (Native.nativeGlobalIdentity global))
        _ -> Right ()
    unless (map observeGroup observed == map candidateGroup (candidateGroups candidate))
      (Left CandidateNativeCensusGroupsMismatch)
    Right census
  where
    descriptor = candidateNativeCensus candidate
    path = candidateNativeCensusPath descriptor
    seal = candidateNativeCensusSha256 descriptor
    observeGroup group = (Native.nativeGroupOrdinal group,Native.nativeGroupBinders group,
      [ (Native.nativeGlobalIdentity global,Native.nativeGlobalRep global,
          Native.nativeGlobalSignature global,Native.nativeGlobalEvaluated global,
          case Native.nativeGlobalImport global of
            Native.NativeRetainedImport _ generation -> Just (fromIntegral generation)
            _ -> Nothing)
      | global <- Native.nativeGroupGlobals group])
    candidateGroup group = (candidateGroupOrdinal group,candidateGroupBinders group,
      [ (candidateGlobalIdentity global,candidateGlobalRep global,candidateGlobalSignature global,
          candidateGlobalEvaluated global,candidateGlobalGeneration global)
      | global <- candidateGroupGlobals group])

validateCanonicalInterfaces
  :: String -> [(ExactIfaceArtifact,FilePath,String)]
  -> [((String,String),CanonicalInterfaceDescriptor)]
  -> IO (Map.Map (String,String) CanonicalInterfaceProof)
validateCanonicalInterfaces producer selectedInterfaces =
  validateCanonicalInterfacesWithValueSeals producer selectedInterfaces Map.empty

validateCanonicalInterfacesWithValueSeals
  :: String -> [(ExactIfaceArtifact,FilePath,String)] -> Map.Map (String,String) String
  -> [((String,String),CanonicalInterfaceDescriptor)]
  -> IO (Map.Map (String,String) CanonicalInterfaceProof)
validateCanonicalInterfacesWithValueSeals = validateCanonicalInterfacesWithReader readBoundedFile

validateCanonicalInterfacesWithReader :: RequestInputReader -> String
  -> [(ExactIfaceArtifact,FilePath,String)] -> Map.Map (String,String) String
  -> [((String,String),CanonicalInterfaceDescriptor)]
  -> IO (Map.Map (String,String) CanonicalInterfaceProof)
type VerifiedInputReader = FilePath -> Int -> String -> IO BS.ByteString

verifyInputWith :: RequestInputReader -> VerifiedInputReader
verifyInputWith readInput path bound sha = do
  bytes <- readInput path bound
  unless (digest bytes == sha) (fail "selected exact input changed")
  pure bytes

readCertificateWith :: RequestInputReader -> CanonicalInterfaceDescriptor -> IO CanonicalModuleCertificate
readCertificateWith readInput descriptor = do
  bytes <- verifyInputWith readInput (descriptorCertificatePath descriptor) (4 * 1024 * 1024)
    (descriptorCertificateSha256 descriptor)
  decodeCertificateBytes bytes

decodeCertificateBytes :: BS.ByteString -> IO CanonicalModuleCertificate
decodeCertificateBytes bytes = do
  timing <- readTimingEnabled
  emitCount timing "exact_scope.certificate_decodes" 1
  certificate <- case deserialiseFromBytes (decodeCanonicalModuleCertificate (BS.length bytes)) (BL.fromStrict bytes) of
    Left failure -> fail (show failure)
    Right (remaining,value)
      | BL.null remaining -> pure value
      | otherwise -> fail "canonical module certificate has trailing bytes"
  unless (toStrictByteString (encodeCanonicalModuleCertificate certificate) == bytes)
    (fail "noncanonical module certificate encoding")
  pure certificate

validateCanonicalInterfacesWithReader readInput producer = validateCanonicalInterfacesUsing
  (validateCanonicalRowUsing (verifyInputWith readInput) (readCertificateWith readInput) producer)

validateCanonicalInterfacesUsing :: (InterfaceRow -> a -> IO CanonicalInterfaceProof)
  -> [InterfaceRow] -> Map.Map InterfaceOwner String -> [(InterfaceOwner,a)]
  -> IO (Map.Map InterfaceOwner CanonicalInterfaceProof)
validateCanonicalInterfacesUsing validateRow selectedInterfaces valueSeals descriptors = do
  let interfaces = Map.fromList
        [((exactUnit iface,exactModule iface),(iface,packages,packageSha))
        | (iface,packages,packageSha) <- selectedInterfaces]
  unless (Map.size interfaces == length selectedInterfaces)
    (fail "canonical proof has conflicting selected interface owners")
  let selectedSeals = Map.map (exactSha256 . (\(iface,_,_) -> iface)) interfaces
  unless (all (\(key,seal) -> maybe True (== seal) (Map.lookup key selectedSeals))
      (Map.toAscList valueSeals))
    (fail "captured value interface conflicts with selected canonical owner")
  let available = Map.union selectedSeals valueSeals
  proofs <- forM descriptors $ \(key,descriptor) -> do
    (iface,packages,packageSha) <- maybe (fail "canonical proof has no exact interface") pure
      (Map.lookup key interfaces)
    proof <- validateRow (iface,packages,packageSha) descriptor
    let certificate = canonicalFacts proof
    let requirements = certificateRequirements certificate
    let matchesRequirement (required,seal) = Map.lookup required available == Just seal
    unless (Map.keysSet requirements == Set.fromList (exactRequirements iface)
        && all matchesRequirement (Map.toAscList requirements))
      (fail "canonical module requirements differ from selected exact interfaces")
    pure (key,proof)
  pure (Map.fromList proofs)

-- Authenticate one producer-issued row independently of any receiving
-- selection. Closure selection belongs to the demanding compiler operation;
-- passive historical custody cannot issue that authority.
validateCanonicalRowUsing :: VerifiedInputReader
  -> (CanonicalInterfaceDescriptor -> IO CanonicalModuleCertificate)
  -> String -> InterfaceRow -> CanonicalInterfaceDescriptor -> IO CanonicalInterfaceProof
validateCanonicalRowUsing verifiedInput readCertificate producer row descriptor = do
  certificate <- readCertificate descriptor
  validateCanonicalRow verifiedInput producer row (descriptor,certificate)

validateCanonicalRow :: VerifiedInputReader -> String -> InterfaceRow
  -> (CanonicalInterfaceDescriptor,CanonicalModuleCertificate) -> IO CanonicalInterfaceProof
validateCanonicalRow verifiedInput producer row@(iface,packages,packageSha) (descriptor,certificate) = do
  unless (certificateProducer certificate == producer
      && certificateOwner certificate == rowOwner row
      && certificateInterface certificate == exactSha256 iface
      && certificatePackages certificate == packageSha
      && certificateCore certificate == (canonicalCoreSha256 <$> descriptorCore descriptor)
      && Map.keysSet (certificateRequirements certificate) == Set.fromList (exactRequirements iface))
    (fail "canonical module certificate differs from exact owner or payload")
  unless (case descriptorPurpose descriptor of
      CandidateCarrier -> True
      ScopeInterface role -> role == originRole (certificateOrigin certificate))
    (fail "canonical module origin differs from its exact interface role")
  _ <- verifiedInput (exactPath iface) (32 * 1024 * 1024) (certificateInterface certificate)
  _ <- verifiedInput packages (4 * 1024 * 1024) (certificatePackages certificate)
  pure CanonicalInterfaceProof
    { proofCertificatePath = descriptorCertificatePath descriptor
    , proofCertificateSha256 = descriptorCertificateSha256 descriptor
    , proofCoreArtifact = descriptorCore descriptor
    , proofInterfaceInput = row
    , proofNativeInput = Nothing
    , proofExecutionGraphs = []
    , proofInputCustody = DescriptorInputs
    , canonicalFacts = certificate
    }

-- Local issuance has ordered, distinct home and requirement keys by
-- construction. Enforce the field constraints of the wire reader, including
-- rejecting text that encoding would silently replace.
validateIssuedCertificate :: CanonicalModuleCertificate -> IO ()
validateIssuedCertificate certificate = do
  let validText value = not (null value) && all (\c -> c < '\xD800' || c > '\xDFFF') value
      validOwner (unit,name) = validText unit && validText name
      requirements = certificateRequirements certificate
  unless (all isCanonicalDigest [certificateProducer certificate,certificateSource certificate
        ,certificateInterface certificate,certificatePackages certificate]
      && maybe True isCanonicalDigest (certificateCore certificate)
      && all isCanonicalDigest requirements)
    (fail "invalid canonical digest")
  unless (all validText (certificateHomeUnits certificate) && validOwner (certificateOwner certificate)
      && all validOwner (Map.keys requirements))
    (fail "invalid canonical module name or home unit")
  case certificateOrigin certificate of
    SourceOriginal imports -> do
      unless (length imports <= canonicalImportLimit) (fail "exact scope inventory exceeds bound")
      forM_ imports $ \(qualifier,name,_,_) -> do
        unless (validText name) (fail "invalid canonical source import")
        unless (case qualifier of
            DependencyUnqualified -> True
            DependencyThisUnit unit -> validText unit
            DependencyOtherUnit unit -> validText unit)
          (fail "invalid canonical source qualifier")
    NativeAuthoredDeclaration _ -> fail "source issuer cannot certify a native declaration"
  validateCanonicalFacts certificate

canonicalImportLimit :: Int
canonicalImportLimit = 4096

validateCanonicalFacts :: MonadFail m => CanonicalModuleCertificate -> m ()
validateCanonicalFacts certificate = do
  let homeSet = certificateHomeUnits certificate
      key = certificateOwner certificate
      requirements = certificateRequirements certificate
  unless (Set.member (fst key) homeSet && all (\(unit,_) -> Set.member unit homeSet) (Map.keys requirements)
      && Map.notMember key requirements)
    (fail "invalid canonical module requirement inventory")
  case certificateOrigin certificate of
    SourceOriginal imports -> do
      forM_ imports $ \(qualifier,_,_,home) ->
        unless (case home of
          Nothing -> case qualifier of
            DependencyThisUnit _ -> False
            _ -> True
          Just importedUnit -> importedUnit `Set.member` homeSet && case qualifier of
            DependencyUnqualified -> True
            DependencyThisUnit selectedUnit -> selectedUnit == importedUnit
            DependencyOtherUnit _ -> False) (fail "invalid canonical source owner")
      let shapes = [(qualifier,name,boot) | (qualifier,name,boot,_) <- imports]
      unless (and (zipWith (<) shapes (drop 1 shapes)))
        (fail "invalid canonical source import order")
    NativeAuthoredDeclaration gen@(Generation generation) ->
      unless (generation > 0 && key == ("main",sessionModuleString (SessionModule LibMod gen)))
        (fail "native canonical origin differs from its reserved identity")

-- Every encoded item consumes at least one byte. The bounded certificate
-- payload limits list cardinality without imposing the cache's candidate cap.
decodeCanonicalModuleCertificate :: Int -> Decoder s CanonicalModuleCertificate
decodeCanonicalModuleCertificate payloadBytes = do
  array 13
  magic <- string
  version <- decodeWord
  profile <- string
  unless (magic == "TPFINALMODULE" && version == 3
      && profile == "tidepool-ghc-finalized-module-v1")
    (fail "unsupported canonical module certificate")
  producer <- canonicalDigest
  homes <- bounded payloadBytes nonempty
  unless (not (null homes) && and (zipWith (<) homes (drop 1 homes)))
    (fail "invalid complete home unit inventory")
  let homeSet = Set.fromDistinctAscList homes
  key <- (,) <$> nonempty <*> nonempty
  source <- canonicalDigest
  interface <- canonicalDigest
  packages <- canonicalDigest
  token <- peekTokenType
  core <- if token == TypeNull then decodeNull >> pure Nothing else Just <$> canonicalDigest
  requirements <- bounded payloadBytes (array 3 >> ((,) <$> ((,) <$> nonempty <*> nonempty) <*> canonicalDigest))
  unless (and (zipWith (<) (map fst requirements) (drop 1 (map fst requirements))))
    (fail "invalid canonical module requirement inventory")
  originCount <- decodeListLen
  originTag <- string
  origin <- case (originTag,originCount) of
    ("source-original",2) -> do
      imports <- bounded canonicalImportLimit $ do
        array 4
        rawQualifier <- string
        qualifier <- maybe (fail "invalid canonical source qualifier") pure (parseDependencyQualifier rawQualifier)
        name <- nonempty
        boot <- decodeBool
        token' <- peekTokenType
        home <- if token' == TypeNull then decodeNull >> pure Nothing else Just <$> nonempty
        pure (qualifier,name,boot,home)
      pure (SourceOriginal imports)
    ("native-authored-declaration",2) -> NativeAuthoredDeclaration . Generation <$> decodeWord64
    _ -> fail "unsupported canonical module origin"
  let certificate = CanonicalModuleCertificate producer homeSet key source interface packages core
        (Map.fromDistinctAscList requirements) origin
  validateCanonicalFacts certificate
  pure certificate

encodeCanonicalModuleCertificate :: CanonicalModuleCertificate -> E.Encoding
encodeCanonicalModuleCertificate certificate = E.encodeListLen 13
  <> text "TPFINALMODULE" <> E.encodeWord 3 <> text "tidepool-ghc-finalized-module-v1"
  <> text (certificateProducer certificate)
  <> list text (Set.toAscList (certificateHomeUnits certificate))
  <> text (fst (certificateOwner certificate)) <> text (snd (certificateOwner certificate))
  <> text (certificateSource certificate) <> text (certificateInterface certificate)
  <> text (certificatePackages certificate)
  <> maybe E.encodeNull text (certificateCore certificate)
  <> list (\((unit,name),seal) -> E.encodeListLen 3 <> text unit <> text name <> text seal)
      (Map.toAscList (certificateRequirements certificate))
  <> case certificateOrigin certificate of
    SourceOriginal imports -> E.encodeListLen 2 <> text "source-original"
      <> list (\(qualifier,name,boot,home) -> E.encodeListLen 4
        <> text (renderDependencyQualifier qualifier) <> text name <> E.encodeBool boot
        <> maybe E.encodeNull text home) imports
    NativeAuthoredDeclaration (Generation generation) ->
      E.encodeListLen 2 <> text "native-authored-declaration" <> E.encodeWord64 generation
  where
    text = E.encodeString . T.pack
    list encode values = E.encodeListLen (fromIntegral (length values)) <> foldMap encode values

canonicalDigest :: Decoder s String
canonicalDigest = do
  value <- digestField
  unless (isCanonicalDigest value)
    (fail "invalid canonical digest")
  pure value

isCanonicalDigest :: String -> Bool
isCanonicalDigest value = length value == 64 && value /= replicate 64 '0'
  && all (`elem` ("0123456789abcdef" :: String)) value

-- Recheck the entire producer-owned closure in the consuming transaction;
-- no source file is a substitute for an admitted original interface.
data ExactScopeValidationReason
  = ExplicitScopeValidation
  | CheckedReceiptPublication
  | RetainedReceiptPublication
  | RetainedProductsPublication
  deriving (Eq, Show)

validationReasonName :: ExactScopeValidationReason -> String
validationReasonName reason = case reason of
  ExplicitScopeValidation -> "explicit_scope_validation"
  CheckedReceiptPublication -> "checked_receipt_publication"
  RetainedReceiptPublication -> "retained_receipt_publication"
  RetainedProductsPublication -> "retained_products_publication"

revalidateExactScope :: HscEnv -> ExactScope -> IO (Either String ())
revalidateExactScope env scope = revalidateExactScopesAt ExplicitScopeValidation env [scope]

-- A terminal operation can own several scopes with shared paths. It observes
-- current manifests, package resolution and the operation's fresh outputs in
-- one bounded map. Captured original bodies are carried by their byte owner.
revalidateExactScopesAt :: ExactScopeValidationReason -> HscEnv -> [ExactScope] -> IO (Either String ())
revalidateExactScopesAt reason env scopes = revalidateExactScopesAtWithOutputs reason env scopes emptyFreshOutputSeals

-- Freshly materialized outputs participate in the same bounded terminal proof
-- as selected scopes. Captured inputs are not reconstructed here: only output
-- seals supplied by the operation that wrote them are observed.
revalidateExactScopesAtWithOutputs
  :: ExactScopeValidationReason -> HscEnv -> [ExactScope]
  -> FreshOutputSeals -> IO (Either String ())
revalidateExactScopesAtWithOutputs reason env scopes (FreshOutputSeals _ _ outputs) = do
  timing <- readTimingEnabled
  summary <- readSummaryTimingEnabled
  totals <- newIORef Nothing
  let inputCount = sum [requestInputCount inputs
        | scope <- scopes, Just inputs <- [scopeCapturedInputs scope]]
      readCounts = do
        observed <- readIORef totals
        pure ([ ("scope_count",fromIntegral (length scopes))
          ,("input_count",fromIntegral inputCount)]
          ++ case observed of
            Nothing -> []
            Just (observations,bytes) ->
              [("observed_file_count",fromIntegral observations),("observed_bytes",bytes)])
      validate = timeDetailPhase timing "exact_scope" "revalidate" $ do
        result <- try (withFileObservations $ \observations -> do
          outcome <- try (forM_ scopes $ \scope -> do
            observeSeal observations (scopeManifestPath scope) (Just (4 * 1024 * 1024))
              (scopeRequestSha256 scope) "exact scope request changed"
            validateInputClosure (scopeProducerSha256 scope) (scopeInputs scope) (scopeProducts scope)
            validatePreviewOriginalTarget scope (scopeInterfaceEvidence scope)
            let AdmittedScopeInputs _ _ roots _ _ = scopeInputs scope
            revalidateAdmittedPackageImports observations env roots >>= either fail pure
            manifest <- observeFile observations (scopeManifestPath scope) (Just (4 * 1024 * 1024))
            -- Preserve the proof marker; observed_file alone counts actual reads.
            emitCount timing ("hash_bytes.scope_revalidation." ++ scopeRequestSha256 scope)
              (fromIntegral (observedByteCount manifest))
            pure ())
            :: IO (Either IOException ())
          outputOutcome <- try (forM_ outputs $ \(path,sha,location) -> case location of
            Physical bound -> observeSeal observations path (Just bound) (hexBytes sha) "fresh exact output changed before publication"
            ReceiverHeld _ -> pure ())
            :: IO (Either IOException ())
          observed <- fileObservationTotals observations
          writeIORef totals (Just observed)
          either throwIO pure outcome
          either throwIO pure outputOutcome)
          :: IO (Either IOException ())
        pure $ either (Left . show) Right result
  withValidationTiming summary "exact_scope" (validationReasonName reason) readCounts validate

data OfferedScope = OfferedScope String String [(ExactIfaceArtifact,FilePath,String)]
  [((String,String),[(String,String)])] [ExactProduct] [ExecutionSourceRef]
  ExactScopePurpose (Maybe (RequestHelperRecipe,RequestTypeSignatures))
  [((String,String),[(String,String)])]

validateOwnedInputImages :: OfferedScope -> [(String,FilePath)]
  -> [((String,String),ParsedInterfaceEvidence)] -> [OfferedNativeProduct]
  -> [OfferedHistoricalGroups] -> [OriginalInputImage] -> IO ()
validateOwnedInputImages (OfferedScope producer _ rows _ products _ _ _ _) graphs evidence census historical images = do
  unless (Set.size (Set.fromList [key | OriginalInputImage _ key _ _ <- images]) == length images)
    (fail "selected exact scope has conflicting original image owners")
  let parts = [(kind,originalInputPath reference,originalInputSha256 reference)
        | OriginalInputImage _ _ _ inputs <- images, (kind,reference) <- inputs]
      historicalParts = [((unit,name),(InputCensus,path,sha))
        | ((unit,name,_,_,_),(path,sha),_,_) <- historical]
      expected = [(kind,path,sha) | (iface,packages,packageSha) <- rows
        , (kind,path,sha) <- [(InputInterface,exactPath iface,exactSha256 iface),(InputPackages,packages,packageSha)]]
        ++ concat [case proof of
            ParsedModuleEvidence descriptor ->
              [(InputCertificate,descriptorCertificatePath descriptor,descriptorCertificateSha256 descriptor)]
                ++ [(InputCore,canonicalCorePath core,canonicalCoreSha256 core) | core <- maybe [] pure (descriptorCore descriptor)]
            _ -> [] | (_,proof) <- evidence]
        ++ [(InputNative,originalProductPath product,originalProductSha256 product) | product <- products]
        ++ [(InputCensus,path,sha) | OfferedNativeProduct _ _ (path,sha) _ _ _ <- census]
        ++ map snd historicalParts
        ++ [(InputGraph,path,sha) | (sha,path) <- graphs]
      ownedParts = [((exactUnit iface,exactModule iface),(kind,path,sha)) | (iface,packages,packageSha) <- rows
        , (kind,path,sha) <- [(InputInterface,exactPath iface,exactSha256 iface),(InputPackages,packages,packageSha)]]
        ++ concat [case proof of
            ParsedModuleEvidence descriptor -> [(key,(InputCertificate,descriptorCertificatePath descriptor,descriptorCertificateSha256 descriptor))]
              ++ [(key,(InputCore,canonicalCorePath core,canonicalCoreSha256 core)) | core <- maybe [] pure (descriptorCore descriptor)]
            _ -> [] | (key,proof) <- evidence]
        ++ [((originalUnit product,originalModule product),(InputNative,originalProductPath product,originalProductSha256 product)) | product <- products]
        ++ [((originalUnit product,originalModule product),(InputCensus,path,sha)) | OfferedNativeProduct product _ (path,sha) _ _ _ <- census]
      byOwner = Map.fromListWith Set.union [(key,Set.singleton part) | (key,part) <- ownedParts ++ historicalParts]
  unless (Set.fromList parts == Set.fromList expected)
    (fail "owned original images differ from the receiving exact input projection")
  forM_ images $ \(OriginalInputImage issued key _ inputs) -> do
    unless (issued == producer && Map.member key byOwner)
      (fail "owned original image has another compiler producer or owner")
    let supplied = Set.fromList [(kind,originalInputPath reference,originalInputSha256 reference)
          | (kind,reference) <- inputs, kind /= InputGraph]
    unless (Map.lookup key byOwner == Just supplied)
      (fail "owned original image parts differ from their exact semantic owner")

decodeInterfaceRows :: Decoder s [(InterfaceRow,ParsedInterfaceEvidence)]
decodeInterfaceRows = bounded 4096 decodeInterfaceRow

decodeInterfaceRow :: Decoder s (InterfaceRow,ParsedInterfaceEvidence)
decodeInterfaceRow = do
  array 8
  unit <- nonempty
  name <- nonempty
  path <- absolute
  sha <- digestField
  requirements <- bounded 4096 owner
  packages <- absolute
  packageSha <- digestField
  unique "exact requirements" requirements
  evidenceCount <- decodeListLen
  evidenceRole <- string
  evidence <- case (evidenceRole,evidenceCount) of
    (role,5) | role == "module" || role == "native-declaration" -> do
      certificatePath <- absolute
      certificateSha <- canonicalDigest
      coreToken <- peekTokenType
      core <- if coreToken == TypeNull then do
        decodeNull
        decodeNull
        pure Nothing
        else Just <$> (CanonicalCoreArtifact <$> absolute <*> canonicalDigest)
      pure (ParsedModuleEvidence (CanonicalInterfaceDescriptor certificatePath certificateSha core
        (ScopeInterface (if role == "module" then SourceOriginalRole else NativeDeclarationRole))))
    ("join",1) -> pure ParsedJoinEvidence
    ("value",1) -> pure ParsedValueEvidence
    _ -> fail "unsupported exact interface evidence role"
  pure ((ExactIfaceArtifact unit name path sha requirements, packages, packageSha),evidence)

-- Logical world inputs contain only immutable bytes and authenticated facts.
-- The request interface decoder remains owned by the compiler universe.
data WorldInputFacts = WorldInputFacts !String !BS.ByteString !WorldInputPayload

worldInputsIdentity :: WorldInputFacts -> String
worldInputsIdentity (WorldInputFacts identity _ _) = identity

worldInputsIdentityBytes :: WorldInputFacts -> BS.ByteString
worldInputsIdentityBytes (WorldInputFacts _ bytes _) = bytes

worldInputsPayload :: WorldInputFacts -> WorldInputPayload
worldInputsPayload (WorldInputFacts _ _ payload) = payload

-- This owner is issued at acquisition, never recovered from a digest. It
-- travels with the entire immutable selection, including its physical custody.
data WorldInputPayload = WorldInputPayload
  { payloadOwner :: !Unique
  , payloadCompilerIdentityBytes :: !(BS.ByteString)
  , payloadProducer :: !(BS.ByteString)
  , payloadProfile :: !(BS.ByteString)
  , payloadSources :: !(CapturedWorldSources)
  , worldInputsBaseRows :: !(Map.Map InterfaceOwner WorldAdmittedRow)
  , worldInputsVisibleRows :: !(Map.Map InterfaceOwner WorldAdmittedRow)
  , worldInputsDependencyRows :: !(Map.Map WorldArtifactBinding WorldDependencyEntry)
  , worldInputsVisibleSemantic :: !(Map.Map BS.ByteString ScopeInterfaceInput)
  , worldInputsCustody :: !(RequestOriginalInputs)
  , worldInputsCustodyUsers :: !(Map.Map FilePath Int)
  , worldInputsFrontier :: !(VerifiedWorldFrontier)
  , worldInputsSourceCharge :: !((Integer,Int))
  , worldInputsRowCharge :: !((Integer,Int))
  , worldInputsBindingRows :: !(Map.Map BS.ByteString (WorldBindingRow,BS.ByteString,Integer,Int))
  , worldInputsBindingSemanticUsers :: !(Map.Map BS.ByteString Int)
  , payloadBindingScope :: !(Word64)
  , payloadBindings :: !(Map.Map String WorldBinding)
  , worldInputsBindingCharge :: !((Integer,Int))
  , worldInputsPrimary :: !(WorldPrimaryFacts)
  , ownedWorldInputsLexicalSurface :: !(WorldLexicalSurface)
  }

instance Eq WorldInputPayload where
  a == b = payloadOwner a == payloadOwner b

instance Ord WorldInputPayload where
  compare a b = compare (payloadOwner a) (payloadOwner b)

worldInputsProducer, worldInputsProfile, worldInputsCompilerIdentityBytes :: WorldInputFacts -> BS.ByteString
worldInputsProducer = payloadProducer . worldInputsPayload
worldInputsProfile = payloadProfile . worldInputsPayload
worldInputsCompilerIdentityBytes = payloadCompilerIdentityBytes . worldInputsPayload

worldInputsSources :: WorldInputFacts -> CapturedWorldSources
worldInputsSources = payloadSources . worldInputsPayload

worldInputsBindingScope :: WorldInputFacts -> Word64
worldInputsBindingScope = payloadBindingScope . worldInputsPayload

worldInputsBindings :: WorldInputFacts -> Map.Map String WorldBinding
worldInputsBindings = payloadBindings . worldInputsPayload

worldInputsCompilerIdentity :: WorldInputFacts -> String
worldInputsCompilerIdentity = hexBytes . worldInputsCompilerIdentityBytes

-- This result contains reconstruction facts, never a lineage or execution
-- grant. Request admission selects the exact held predecessor; Rust's checked
-- item owner issues the prefix relationship. A compatible verified predecessor
-- may reconstruct the same immutable next product.
data WorldSuccessorInputs = WorldSuccessorInputs WorldInputFacts (Set.Set String)

worldSuccessorFacts :: WorldSuccessorInputs -> WorldInputFacts
worldSuccessorFacts (WorldSuccessorInputs facts _) = facts

worldSuccessorChangedAliases :: WorldSuccessorInputs -> Set.Set String
worldSuccessorChangedAliases (WorldSuccessorInputs _ aliases) = aliases

data WorldDependencyEntry = WorldDependencyEntry !WorldAdmittedRow !Int

-- The admitted sidecar facts share the row's bounded byte owner and lifetime.
-- They cannot outlive row retirement through a separate package-fact cache.
data WorldAdmittedRow = WorldAdmittedRow !OfferedWorldRow !ScopeInterfaceInput !BS.ByteString !(Integer,Int) !PackageImportEvidence

worldAdmittedInput :: WorldAdmittedRow -> ScopeInterfaceInput
worldAdmittedInput (WorldAdmittedRow _ input _ _ _) = input

-- Incoming block bodies are copied out of transport envelopes once. Persistent
-- maps share unchanged bodies and child sets; root reference counts retire only
-- newly unreachable paths, without scanning the retained graph.
data VerifiedWorldFrontier = VerifiedWorldFrontier
  !(Map.Map BS.ByteString BS.ByteString) !(Map.Map BS.ByteString (Set.Set BS.ByteString))
  !(Map.Map BS.ByteString Int) ![BS.ByteString] !(Integer,Int)

worldFrontierBodies :: VerifiedWorldFrontier -> Map.Map BS.ByteString BS.ByteString
worldFrontierBodies (VerifiedWorldFrontier blocks _ _ _ _) = blocks

-- The active notebook declaration and the actor’s protected facade imports
-- carry their separate selections. Both belong to the logical product.
-- A lost checked value shadows inherited unqualified names in this scope.
-- The selected declaration interfaces retain their complete original exports.
data WorldLexicalSurface = WorldLexicalSurface
  { ownedLexicalImportLines :: [String]
  , ownedLexicalDeclaration :: Maybe WorldDeclarationSurface
  , worldLexicalProjections :: [WorldDeclarationSurface]
  , ownedLexicalObservation :: Maybe WorldObservationScaffold
  , ownedLexicalUnavailableValues :: !(Set.Set String)
  , worldLexicalCharge :: (Integer,Int)
  }

data WorldObservationProfile = WorldWorkbenchObservation | WorldHostCarrierObservation
  deriving (Eq,Show)

-- This immutable source/type witness is part of the logical lexical product.
-- Its generated bodies are never runtime values or native execution inputs.
data WorldObservationScaffold = WorldObservationScaffold WorldObservationProfile String [String]
  (Maybe (RequestHelperRecipe,RequestTypeSignatures)) (Maybe CheckedSignature)

worldObservationProfile :: WorldObservationScaffold -> WorldObservationProfile
worldObservationProfile (WorldObservationScaffold profile _ _ _ _) = profile

worldObservationFragment :: WorldObservationScaffold -> String
worldObservationFragment (WorldObservationScaffold _ fragment _ _ _) = fragment

worldObservationImports :: WorldObservationScaffold -> [String]
worldObservationImports (WorldObservationScaffold _ _ imports _ _) = imports

worldObservationRequestTypes :: WorldObservationScaffold -> Maybe (RequestHelperRecipe,RequestTypeSignatures)
worldObservationRequestTypes (WorldObservationScaffold _ _ _ request _) = request

worldObservationInputType :: WorldObservationScaffold -> Maybe CheckedSignature
worldObservationInputType (WorldObservationScaffold _ _ _ _ input) = input

-- Installed references authenticate the full interface binding. Its hydrated
-- GHC exports supply their surface; a producer-offered vector must also match.
data WorldDeclarationSurface = WorldDeclarationSurface ScopeInterfaceInput (Maybe [DeclarationExport])

worldInputsLexicalSurface :: WorldInputFacts -> WorldLexicalSurface
worldInputsLexicalSurface = ownedWorldInputsLexicalSurface . worldInputsPayload

-- Complete import statements rendered by the publication owner.
worldLexicalImportLines :: WorldLexicalSurface -> [String]
worldLexicalImportLines = ownedLexicalImportLines

worldLexicalDeclaration :: WorldLexicalSurface -> Maybe WorldDeclarationSurface
worldLexicalDeclaration = ownedLexicalDeclaration

worldLexicalObservation :: WorldLexicalSurface -> Maybe WorldObservationScaffold
worldLexicalObservation = ownedLexicalObservation

worldLexicalUnavailableValues :: WorldLexicalSurface -> Set.Set String
worldLexicalUnavailableValues = ownedLexicalUnavailableValues

-- Import refinement gives the last declaration group precedence. A published
-- notebook declaration keeps the same shadowing it had in its authored cell.
worldLexicalDeclarations :: WorldLexicalSurface -> [WorldDeclarationSurface]
worldLexicalDeclarations surface = worldLexicalProjections surface ++ maybeToList (worldLexicalDeclaration surface)

worldDeclarationInterface :: WorldDeclarationSurface -> ExactIfaceArtifact
worldDeclarationInterface (WorldDeclarationSurface (ScopeInterfaceInput (artifact,_,_) _) _) = artifact

worldDeclarationExports :: WorldDeclarationSurface -> Maybe [DeclarationExport]
worldDeclarationExports (WorldDeclarationSurface _ exports) = exports

-- Current occurrence selection is distinct from the referenced row's owner.
-- In particular, a reexport's defining SymbolIdentity need not name that row.
data WorldBinding = WorldBinding
  { worldBindingSymbol :: SymbolIdentity
  , worldBindingSessionVar :: Word64
  , worldBindingScope :: Word64
  , worldBindingGeneration :: Word64
  , worldBindingRow :: WorldBindingRow
  }

-- The semantic row is authenticated against captured visible input bytes.
-- Certified artifact/receipt identities are passive provenance issued by the
-- closed Rust CheckedValueArtifact constructor, not an independently checked
-- compiler receipt or a native/runtime permission in this receiver.
data WorldBindingRow = WorldBindingRow
  { worldBindingRowInterface :: InterfaceRow
  , worldBindingSemanticRow :: BS.ByteString
  , worldBindingLeafBinding :: WorldArtifactBinding
  , worldBindingDependencyManifest :: Map.Map WorldArtifactBinding BS.ByteString
  , worldBindingCertifiedArtifact :: BS.ByteString
  , worldBindingCompilerReceipt :: BS.ByteString
  , worldBindingRowFactCID :: BS.ByteString
  }

worldBindingInterfaceArtifact :: WorldBinding -> ExactIfaceArtifact
worldBindingInterfaceArtifact binding =
  let (artifact,_,_) = worldBindingRowInterface (worldBindingRow binding)
  in artifact

-- Select by submitted occurrences in the already admitted namespace. Value
-- bodies and their authenticated checked-value role enter the shared decoder
-- together with their manifest-selected TYPE closures.
readWorldBindingInputs :: WorldInputReader -> HscEnv -> WorldInputFacts -> [String]
  -> IO (Either String ([(String,WorldBinding)],[(VerifiedExactInterface,ArtifactBytes)],
      Map.Map InterfaceOwner WorldTypeClosureEntry))
readWorldBindingInputs owner env facts occurrences = do
  let payload = worldInputsPayload facts
      selected = [(name,value) | name <- occurrences,Just value <- [Map.lookup name (payloadBindings payload)]]
      dependency key = case Map.lookup key (worldInputsDependencyRows payload) of
        Just (WorldDependencyEntry row _) -> Just row
        Nothing -> Nothing
  if length selected /= length occurrences
    then pure (Left "world value demand contains an unbound occurrence")
    else fmap (\(captured,types) -> (selected,captured,types)) <$>
      readWorldSelectedBindingInputs owner env facts (worldInputsCustody payload)
        (worldInputsVisibleRows payload) dependency (map snd selected)

-- Selected operands and namespace demands use the same checked-row reader. The
-- row manifest selects its TYPE closure from the corresponding owned custody.
readWorldSelectedBindingInputs :: WorldInputReader -> HscEnv -> WorldInputFacts -> RequestOriginalInputs
  -> Map.Map InterfaceOwner WorldAdmittedRow -> (WorldArtifactBinding -> Maybe WorldAdmittedRow) -> [WorldBinding]
  -> IO (Either String ([(VerifiedExactInterface,ArtifactBytes)],Map.Map InterfaceOwner WorldTypeClosureEntry))
readWorldSelectedBindingInputs owner env facts tokens visible dependencies selected = do
  let selectedRows = map worldBindingRow selected
      leafOwners = Set.fromList [rowOwner (worldBindingRowInterface row) | row <- selectedRows]
      manifests = Map.unionsWith (++) [Map.map pure (worldBindingDependencyManifest row) | row <- selectedRows]
  leaves <- forM selectedRows $ \row -> do
    admitted@(WorldAdmittedRow _ input semantic _ _) <-
      maybe (worldCorrupt "world value leaf lacks its admitted owner") pure
        (Map.lookup (rowOwner (worldBindingRowInterface row)) visible)
    unless (semantic == worldBindingSemanticRow row)
      (worldCorrupt "world value leaf differs from its admitted semantic row")
    case input of
      ScopeInterfaceInput _ CheckedValueEvidence -> pure ()
      _ -> worldCorrupt "world value leaf lost its admitted checked evidence"
    pure (worldBindingLeafBinding row,semantic,admitted)
  demanded <- forM (Map.toAscList manifests) $ \(binding,semantics) -> do
    row@(WorldAdmittedRow _ _ semantic _ _) <- maybe (worldCorrupt "world value dependency lacks its admitted owner") pure
      (dependencies binding)
    unless (all (== semantic) semantics) (worldCorrupt "world value dependency differs from its manifest")
    pure (binding,semantic,row)
  allInputs <- readManifestWorldTypeInputs owner env facts tokens (leaves ++ demanded)
  case allInputs of
    Left reason -> pure (Left reason)
    Right entries -> do
      captured <- forM (Set.toAscList leafOwners) $ \key -> do
        entry <- maybe (worldCorrupt "world value lost its selected checked interface") pure (Map.lookup key entries)
        let ScopeInterfaceInput (_,path,sha) _ = case entry of WorldTypeClosureEntry _ _ input _ _ _ -> input
        packages <- capturedRequestInputToken tokens path sha
        pure (worldTypeEntryVerifiedInterface entry,packages)
      pure (Right (captured,entries))

-- A sealed operand is one selected checked row, not an additional World or an
-- executable grant. This tuple has no profile field: the request owner must
-- match the worker profile. Its row and arena authenticate the held producer.
data WorldCellOperandExposure = WorldInputOperand | WorldSessionInputOperand
  deriving (Eq,Show)

data WorldCellOperandInputs = WorldCellOperandInputs WorldCellOperandExposure WorldBinding
  VerifiedExactInterface ArtifactBytes (Map.Map InterfaceOwner WorldTypeClosureEntry) CapturedInterfaceInputs

worldCellOperandExposure :: WorldCellOperandInputs -> WorldCellOperandExposure
worldCellOperandExposure (WorldCellOperandInputs exposure _ _ _ _ _) = exposure

worldCellOperandBinding :: WorldCellOperandInputs -> WorldBinding
worldCellOperandBinding (WorldCellOperandInputs _ binding _ _ _ _) = binding

worldCellOperandInterface :: WorldCellOperandInputs -> ExactIfaceArtifact
worldCellOperandInterface = worldBindingInterfaceArtifact . worldCellOperandBinding

worldCellOperandBody :: WorldCellOperandInputs -> ArtifactBytes
worldCellOperandBody (WorldCellOperandInputs _ _ iface _ _ _) = verifiedExactInterfaceBody iface

worldCellOperandPackages :: WorldCellOperandInputs -> ArtifactBytes
worldCellOperandPackages (WorldCellOperandInputs _ _ _ packages _ _) = packages

worldCellOperandTypes :: WorldCellOperandInputs -> Map.Map InterfaceOwner WorldTypeClosureEntry
worldCellOperandTypes (WorldCellOperandInputs _ _ _ _ types _) = types

worldCellOperandCapturedInputs :: WorldCellOperandInputs -> CapturedInterfaceInputs
worldCellOperandCapturedInputs (WorldCellOperandInputs _ _ _ _ _ inputs) = inputs

readWorldCellOperandWithOwner :: WorldInputReader -> HscEnv -> WorldInputFacts -> FilePath -> BS.ByteString -> BS.ByteString
  -> IO WorldCellOperandInputs
readWorldCellOperandWithOwner owner@(WorldInputReader state _ _) env facts path expectedSHA expectedIdentity = acquire `catch` classify
  where
    classify (failure :: IOException) = throwIO (WorldInputsFailure
      (if isUserError failure then WorldInputsCorrupt else WorldInputsUnavailable) (show failure))
    acquire = do
      unless (isAbsolute path && BS.length expectedSHA == 32 && BS.length expectedIdentity == 32)
        (worldCorrupt "world operand requires an absolute descriptor and SHA256 seal")
      limit <- requestCaptureByteLimit
      let bound = fromInteger (min limit (toInteger (maxBound :: Int)-1))
      ((exposure,reference@(_,_,_,_,cid),blocks,offered,dependencies,acquisition),_) <-
        captureRequestInputTokens Nothing $ \readToken -> do
          descriptor <- readToken path bound
          either worldCorrupt pure (checkArtifactSeal (hexBytes expectedSHA) descriptor)
          let bytes = artifactBytes descriptor
          decodeWorldBytes (decodeWorldCellOperand (BS.length bytes)) bytes
      case offered of
        ((_,ParsedValueEvidence),_) -> pure ()
        _ -> worldCorrupt "world operand requires a checked value row"
      frontier <- verifyWorldBlocks [cid] blocks
      (rows,custody,_) <- admitWorldRows state (worldInputsProducer facts) acquisition (offered:map snd dependencies)
      dependencyRows <- indexWorldDependencies (map fst dependencies) (drop 1 rows)
      visible <- worldRowsByOwner (take 1 rows)
      let eligible = worldVisibleSemantic visible
      (binding,semantic,rowBytes) <- readChangedWorldBinding frontier eligible reference
      _ <- establishWorldDependencies dependencyRows (Map.singleton cid (worldBindingRow binding,semantic,rowBytes,1))
      unless (worldCellOperandIdentity exposure reference == expectedIdentity)
        (worldCorrupt "world operand semantic identity differs from its admitted selection")
      inputs <- readWorldSelectedBindingInputs owner env facts custody visible (`Map.lookup` dependencyRows) [binding]
      case inputs of
        Left reason -> worldCorrupt reason
        Right ([(verified,packages)],types)
          | fst (verifiedExactInterface verified) == worldBindingInterfaceArtifact binding -> do
              capturedInputs <- either throwIO pure (capturedInterfaceInputs
                (verified:map worldTypeEntryVerifiedInterface (Map.elems types)))
              pure (WorldCellOperandInputs exposure binding verified packages types capturedInputs)
        Right _ -> worldCorrupt "world operand lost its one selected checked interface"

-- Identity excludes physical acquisition paths; the selected row CID commits
-- its exact leaf and dependency associations. This digest grants no input rights.
worldCellOperandIdentity :: WorldCellOperandExposure
  -> (SymbolIdentity,Word64,Word64,Word64,BS.ByteString) -> BS.ByteString
worldCellOperandIdentity exposure (symbol,variable,scope,generation,cid) = SHA.hash $
  toStrictByteString (E.encodeListLen 3 <> E.encodeString "TPCWCELLOPERANDIDENTITY1"
    <> E.encodeWord (case exposure of WorldInputOperand -> 0; WorldSessionInputOperand -> 1)
    <> E.encodeListLen 5
    <> E.encodeListLen 5 <> E.encodeString (symbolUnit symbol) <> E.encodeString (symbolModule symbol)
    <> E.encodeString (symbolNamespace symbol) <> E.encodeString (symbolOccurrence symbol)
    <> maybe E.encodeNull E.encodeString (symbolRecordParent symbol)
    <> E.encodeWord64 variable <> E.encodeWord64 scope <> E.encodeWord64 generation <> E.encodeBytes cid)

decodeWorldCellOperand :: Int -> Decoder s (WorldCellOperandExposure,
    (SymbolIdentity,Word64,Word64,Word64,BS.ByteString),[(BS.ByteString,BS.ByteString)],OfferedWorldRow,[(WorldArtifactBinding,OfferedWorldRow)],InputAcquisition)
decodeWorldCellOperand bytes = do
  worldArray 7
  magic <- decodeStringCanonical
  unless (magic == "TPCWCELLOPERAND2") (fail "unsupported compiler world operand")
  exposure <- decodeWordCanonical >>= \case
    0 -> pure WorldInputOperand
    1 -> pure WorldSessionInputOperand
    _ -> fail "unsupported compiler world operand exposure"
  reference <- decodeWorldBindingValueWith worldRawCID
  blocks <- worldFactList bytes (worldArray 2 >> ((,) <$> decodeBytesCanonical <*> decodeBytesCanonical))
  offered <- worldArray 2 >> ((,) <$> decodeInterfaceRow <*> rawWorldDigestCanonical)
  dependencies <- decodeWorldDependencyRows bytes
  acquisition <- decodeInputAcquisition
  pure (exposure,reference,blocks,offered,dependencies,acquisition)

-- Artifact, decoded compiler identity, admitted role and package facts travel
-- together. This is type availability, never source or native execution rights.
data WorldTypeClosureEntry = WorldTypeClosureEntry WorldArtifactBinding BS.ByteString ScopeInterfaceInput VerifiedExactInterface PackageImportEvidence ArtifactBytes

-- The joined consumer checks leaves and dependencies together before an
-- owner-keyed physical decoder can erase their exact logical associations.
mergeWorldTypeInputs :: [WorldBinding] -> [Map.Map InterfaceOwner WorldTypeClosureEntry]
  -> Either String (Map.Map InterfaceOwner WorldTypeClosureEntry)
mergeWorldTypeInputs bindings contributions = do
  let leaves = [(rowOwner (worldBindingRowInterface row),(worldBindingLeafBinding row,worldBindingSemanticRow row))
        | binding <- bindings,let row = worldBindingRow binding]
      entries = concatMap Map.toAscList contributions
      association (WorldTypeClosureEntry binding semantic _ _ _ _) = (binding,semantic)
  _ <- foldM insertWorldTypeAssociation Map.empty (leaves ++ [(key,association entry) | (key,entry) <- entries])
  pure (Map.unions contributions)

insertWorldTypeAssociation :: Map.Map InterfaceOwner (WorldArtifactBinding,BS.ByteString)
  -> (InterfaceOwner,(WorldArtifactBinding,BS.ByteString))
  -> Either String (Map.Map InterfaceOwner (WorldArtifactBinding,BS.ByteString))
insertWorldTypeAssociation rows (key,value) = do
  forM_ (Map.lookup key rows) $ \held -> unless (held == value)
    (Left "world TYPE contributions select conflicting exact bindings")
  pure (Map.insert key value rows)

worldTypeEntryArtifact :: WorldTypeClosureEntry -> ExactIfaceArtifact
worldTypeEntryArtifact (WorldTypeClosureEntry _ _ (ScopeInterfaceInput (artifact,_,_) _) _ _ _) = artifact

worldTypeEntryInterface :: WorldTypeClosureEntry -> ModIface
worldTypeEntryInterface = snd . verifiedExactInterface . worldTypeEntryVerifiedInterface

worldTypeEntryVerifiedInterface :: WorldTypeClosureEntry -> VerifiedExactInterface
worldTypeEntryVerifiedInterface (WorldTypeClosureEntry _ _ _ iface _ _) = iface

worldTypeEntryPackages :: WorldTypeClosureEntry -> PackageImportEvidence
worldTypeEntryPackages (WorldTypeClosureEntry _ _ _ _ packages _) = packages

worldTypeEntryEvidence :: WorldTypeClosureEntry -> ExactInterfaceEvidence
worldTypeEntryEvidence (WorldTypeClosureEntry _ _ (ScopeInterfaceInput _ evidence) _ _ _) = evidence

worldTypeEntryInterfaceBody :: WorldTypeClosureEntry -> ArtifactBytes
worldTypeEntryInterfaceBody (WorldTypeClosureEntry _ _ _ _ _ body) = body

-- Selection borrows facts from the exact admitted row. Its immutable token
-- still authenticates the offered seal. Check installed bytes against the
-- compiler source and require the current environment to select each path.
readWorldPackageInputsWithCustody :: PackageRootSource -> HscEnv -> RequestOriginalInputs -> Map.Map InterfaceOwner WorldAdmittedRow
  -> IO (Either String (Map.Map InterfaceOwner (PackageImportEvidence,ArtifactBytes)))
readWorldPackageInputsWithCustody source env custody rows = do
  packages <- Map.traverseWithKey (\_ (WorldAdmittedRow _ (ScopeInterfaceInput (_,path,sha) _) _ _ evidence) -> do
    body <- capturedRequestInputToken custody path sha
    pure (evidence,body)) rows
  let inputs = Map.map (\row -> case worldAdmittedInput row of ScopeInterfaceInput input _ -> input) rows
      readFacts row = pure $ maybe (Left "world package proof lost its selected owner") (Right . fst)
        (Map.lookup (rowOwner row) packages)
  admitted <- extendAdmittedPackageImportsWithFacts source readFacts emptyAdmittedPackageImports (Map.elems inputs)
  case admitted of
    Left reason -> pure (Left reason)
    Right selection -> do
      valid <- validateAdmittedPackageSelection env selection
      pure (packages <$ valid)

-- Only exact Context-selected associations can supply required home types.
-- Passive custody and other world versions cannot widen this lexical closure.
readWorldTypeInputs :: WorldInputReader -> HscEnv -> WorldInputFacts -> [InterfaceOwner]
  -> IO (Either String (Map.Map InterfaceOwner WorldTypeClosureEntry))
readWorldTypeInputs owner env facts roots = case walk Map.empty roots of
  Left reason -> pure (Left reason)
  Right rows -> readManifestWorldTypeInputs owner env facts (worldInputsCustody payload) (Map.elems rows)
  where
    payload = worldInputsPayload facts
    walk selected [] = Right selected
    walk selected (key:rest) | Map.member key selected = walk selected rest
    walk selected (key:rest) = do
      association <- maybe (Left "demanded type lacks its exact Context association") Right
        (Map.lookup key (worldSelectedPrimary facts))
      let ScopeInterfaceInput (artifact,_,_) _ = worldPrimaryRow association
      unless ((exactUnit artifact,exactModule artifact) == key)
        (Left "world demanded type has another selected interface owner")
      let binding = worldPrimaryInterfaceBinding association
      admitted@(WorldAdmittedRow _ _ semantic _ _) <- case Map.lookup key (worldInputsBaseRows payload) of
        Just row -> Right row
        Nothing -> Left "world TYPE primary association lost its admitted row"
      walk (Map.insert key (binding,semantic,admitted) selected) (exactRequirements artifact ++ rest)


-- Collapse owners only after comparing the exact binding and semantic facts.
-- Custody comes from the demanded product, including operand-local transport.
readManifestWorldTypeInputs :: WorldInputReader -> HscEnv -> WorldInputFacts -> RequestOriginalInputs
  -> [(WorldArtifactBinding,BS.ByteString,WorldAdmittedRow)]
  -> IO (Either String (Map.Map InterfaceOwner WorldTypeClosureEntry))
readManifestWorldTypeInputs (WorldInputReader _ source decoder) env facts custody contributions = case checked >>= validate of
  Left reason -> pure (Left reason)
  Right selected -> do
    let admittedRows = Map.map (\(_,_,row) -> row) selected
        rows = Map.map worldAdmittedInput admittedRows
    packages <- readWorldPackageInputsWithCustody source env custody admittedRows
    case packages of
      Left reason -> pure (Left reason)
      Right packageFacts -> do
        let artifacts = [artifact | ScopeInterfaceInput (artifact,_,_) _ <- Map.elems rows]
            originals = [artifact | ScopeInterfaceInput (artifact,_,_) evidence <- Map.elems rows
              , evidence /= CheckedValueEvidence]
            values = [artifact | ScopeInterfaceInput (artifact,_,_) CheckedValueEvidence <- Map.elems rows]
            readInput artifact = capturedRequestInputToken custody
              (exactPath artifact) (exactSha256 artifact)
        bodies <- Map.fromList <$> mapM (\artifact -> do
          body <- readInput artifact
          pure (exactPath artifact,body)) artifacts
        let selectedBody artifact = maybe (fail "world type closure lost its captured interface token") pure
              (Map.lookup (exactPath artifact) bodies)
        closure <- readCapturedExactIfaceClosureWithCheckedValues decoder selectedBody env originals values
        pure $ do
          verified <- closure
          interfaces <- selectVerifiedExactInterfaceProducts verified artifacts
          let byOwner = Map.fromList [((exactUnit artifact,exactModule artifact),(artifact,iface))
                | iface <- interfaces,let (artifact,_) = verifiedExactInterface iface]
          unless (Map.size byOwner == length interfaces && Map.keysSet byOwner == Map.keysSet rows)
            (Left "world type closure differs from its selected exact interfaces")
          Map.traverseWithKey (\key row@(ScopeInterfaceInput (selectedArtifact,_,_) _) -> do
            (artifact,iface) <- maybe (Left "world type closure lost its decoded interface") Right (Map.lookup key byOwner)
            unless (artifact == selectedArtifact)
              (Left "world type interface differs from its selected artifact")
            (evidence,packageBody) <- maybe (Left "world type closure lost its package proof") Right (Map.lookup key packageFacts)
            body <- maybe (Left "world type closure lost its captured interface token") Right
              (Map.lookup (exactPath artifact) bodies)
            admitted <- case row of
              ScopeInterfaceInput _ CheckedValueEvidence -> admitCheckedValueInterface packageBody iface
              _ -> Right iface
            (binding,semantic,_) <- maybe (Left "world TYPE input lost its exact binding") Right (Map.lookup key selected)
            pure (WorldTypeClosureEntry binding semantic row admitted evidence body)) rows
  where
    validate selected = do
      let rows = Map.map (worldAdmittedInput . (\(_,_,row) -> row)) selected
      let seals = Map.map (\(ScopeInterfaceInput (artifact,_,_) _) -> exactSha256 artifact) rows
      forM_ (Map.elems rows) $ \(ScopeInterfaceInput (artifact,_,_) evidence) -> case evidence of
        ModuleInterfaceEvidence proof -> unless (canonicalRequirementsSelected seals artifact proof)
          (Left "world canonical requirements differ from selected exact interfaces")
        LocalNativeDeclarationEvidence native -> do
          let requirements = localFinalizedRequirements (localNativeProof native)
          unless (Map.keysSet requirements == Set.fromList (exactRequirements artifact)
              && all (\(key,sha) -> Map.lookup key seals == Just sha) (Map.toAscList requirements))
            (Left "world native declaration requirements differ from selected exact interfaces")
        LexicalJoinEvidence -> pure ()
        CheckedValueEvidence -> unless (checkedValueOwner artifact)
          (Left "world checked value type input has another owner")
      pure selected

    payload = worldInputsPayload facts
    checked = foldM insert Map.empty contributions
    insert rows value@(binding,semantic,admitted) = do
      let ScopeInterfaceInput input _ = worldAdmittedInput admitted
      let key = rowOwner input
      _ <- insertWorldTypeAssociation (Map.map (\(held,expected,_) -> (held,expected)) (Map.restrictKeys rows (Set.singleton key)))
        (key,(binding,semantic))
      forM_ (Map.lookup key (worldSelectedPrimary facts)) $ \primary -> do
        unless (worldPrimaryInterfaceBinding primary == binding)
          (Left "world TYPE dependency conflicts with selected primary binding")
        case Map.lookup key (worldInputsBaseRows payload) of
          Just (WorldAdmittedRow _ _ expected _ _) -> unless (expected == semantic)
            (Left "world TYPE dependency conflicts with selected primary semantics")
          Nothing -> Left "world TYPE primary association lost its admitted row"
      pure (Map.insertWith (\_ held -> held) key value rows)

-- An offered export vector is passive until it has been compared to GHC's
-- normalized exports from the selected, hydrated exact interface.
data VerifiedWorldDeclarationSurface = VerifiedWorldDeclarationSurface ExactIfaceArtifact [DeclarationExport] [WorldTypeClosureEntry] !(Maybe HydratedInterfaceClosure)

verifiedWorldDeclarationSourceHomes :: VerifiedWorldDeclarationSurface -> Maybe HydratedInterfaceClosure
verifiedWorldDeclarationSourceHomes (VerifiedWorldDeclarationSurface _ _ _ homes) = homes

verifiedWorldDeclarationInterface :: VerifiedWorldDeclarationSurface -> ExactIfaceArtifact
verifiedWorldDeclarationInterface (VerifiedWorldDeclarationSurface artifact _ _ _) = artifact

verifiedWorldDeclarationExports :: VerifiedWorldDeclarationSurface -> [DeclarationExport]
verifiedWorldDeclarationExports (VerifiedWorldDeclarationSurface _ exports _ _) = exports

verifiedWorldDeclarationTypeInputs :: VerifiedWorldDeclarationSurface -> [WorldTypeClosureEntry]
verifiedWorldDeclarationTypeInputs (VerifiedWorldDeclarationSurface _ _ entries _) = entries

-- A private prefix or operand may supply prior details but can never lend
-- them to another request. Support starts with a graph-free compiler fork.
data WorldDeclarationBasis
  = PrivateDeclarationInputs !HydratedInterfaceClosure
  | NewDeclarationSupport !PackageFinderFacts !HscEnv
  | HeldDeclarationSupport !HydratedInterfaceClosure

hydrateWorldDeclarationInputs :: WorldInputReader -> WorldDeclarationBasis -> HscEnv -> WorldInputFacts
  -> IO (Either String (HscEnv,HydratedInterfaceClosure,[VerifiedWorldDeclarationSurface]))
hydrateWorldDeclarationInputs owner basis initialEnv facts = do
  hydrated <- foldM hydrate (Right (initialEnv,initialInputs,[])) (worldLexicalDeclarations (worldInputsLexicalSurface facts))
  pure (fmap (\(env,inputs,verified) -> (env,inputs,reverse verified)) hydrated)
  where
    initialInputs = case basis of
      PrivateDeclarationInputs inputs -> inputs
      NewDeclarationSupport{} -> emptyHydratedInterfaceClosure
      HeldDeclarationSupport inputs -> inputs
    -- A lexical facade can require the source graph before qualification.
    -- Tie only its dependency-closed source subset on the clean fork. This
    -- keeps declaration and checked-value details out of the reusable knot.
    sourceHomes entries = case basis of
      PrivateDeclarationInputs _ -> pure Nothing
      HeldDeclarationSupport homes -> pure (Just homes)
      NewDeclarationSupport packages boot -> hydrateClosedSourceHomes packages boot
        [worldTypeEntryVerifiedInterface entry | (key,entry) <- Map.toAscList entries
          , worldHasSelectedSource facts key]
    hydrate (Left reason) _ = pure (Left reason)
    hydrate (Right (env,prior,verified)) offered = do
      let artifact = worldDeclarationInterface offered
          key = (exactUnit artifact,exactModule artifact)
      closure <- readWorldTypeInputs owner env facts [key]
      case closure of
        Left reason -> pure (Left reason)
        Right entries -> case Map.lookup key entries of
          Nothing -> pure (Left "world declaration facade lost its selected exact interface")
          Just entry | worldTypeEntryArtifact entry /= artifact ->
            pure (Left "world declaration facade differs from its selected exact interface")
          Just entry -> do
            inputs <- either throwIO pure (capturedInterfaceInputs
              [worldTypeEntryVerifiedInterface value | value <- Map.elems entries])
            support <- if null verified then sourceHomes entries else pure Nothing
            ownerInputs <- hydrateInterfaceInputsWithPrior env (maybe prior id support) inputs
            closure <- either throwIO pure (mergeHydratedInterfaceClosures [prior,hydratedExactInputs ownerInputs])
            let hydrated = hydratedExactEnvironment ownerInputs
            actual <- interfaceExports hydrated (worldTypeEntryInterface entry)
            let exports = normalizeDeclarationExports actual
            pure $ if maybe True ((== exports) . normalizeDeclarationExports) (worldDeclarationExports offered)
              then Right (hydrated,closure,VerifiedWorldDeclarationSurface artifact exports (Map.elems entries) support : verified)
              else Left "world declaration exports differ from its selected exact interface"

worldSelectedPrimary :: WorldInputFacts -> Map.Map InterfaceOwner WorldPrimaryAssociation
worldSelectedPrimary = worldPrimarySelected . worldInputsPrimary . worldInputsPayload

-- The Rust-issued primary role and acquired binding selected this row at cold
-- admission. A passive row with the same module name is never a substitute.
worldHasSelectedPrimary :: WorldInputFacts -> (String,String) -> Bool
worldHasSelectedPrimary facts key = Map.member key (worldSelectedPrimary facts)

-- This proves only that scanning fresh imports cannot discover another
-- selected primary key. It grants neither lexical reach nor source custody.
worldPrimaryKeysCoveredBy :: WorldInputFacts -> Map.Map InterfaceOwner a -> Bool
worldPrimaryKeysCoveredBy facts = Map.isSubmapOfBy (\_ _ -> True) (worldSelectedPrimary facts)

worldHasSelectedSource :: WorldInputFacts -> (String,String) -> Bool
worldHasSelectedSource facts key = case Map.lookup key (worldSelectedPrimary facts) of
  Just association -> case worldPrimaryRow association of
    ScopeInterfaceInput _ (ModuleInterfaceEvidence proof) -> isSourceOriginal (canonicalOrigin proof)
    _ -> False
  _ -> False

-- A passive successor shares its entire payload. Independent selections
-- can share immutable bodies without sharing their paths, semantic rows or
-- decoder authority. Only the first and last owner walk a payload's parts.
data WorldPayloads = WorldPayloads !(Map.Map WorldInputPayload Int) !RetainedBodies

emptyWorldPayloads :: WorldPayloads
emptyWorldPayloads = WorldPayloads Map.empty emptyRetainedBodies

retainWorldPayload :: WorldInputFacts -> WorldPayloads -> (WorldPayloads,(Integer,Int))
retainWorldPayload facts (WorldPayloads owners bodies) =
  let payload = worldInputsPayload facts
      (old,next) = Map.insertLookupWithKey (\_ _ n -> n+1) payload 1 owners
  in case old of
    Just _ -> (WorldPayloads next bodies,(0,0))
    Nothing ->
      let updated = retainInputBodies (worldInputsCustody payload) bodies
      in (WorldPayloads next updated,payloadDelta facts updated bodies)

releaseWorldPayload :: WorldInputFacts -> WorldPayloads -> Maybe (WorldPayloads,(Integer,Int))
releaseWorldPayload facts (WorldPayloads owners bodies) = do
  let payload = worldInputsPayload facts
  n <- Map.lookup payload owners
  if n > 1 then pure (WorldPayloads (Map.insert payload (n-1) owners) bodies,(0,0))
    else do
      updated <- releaseInputBodies (worldInputsCustody payload) bodies
      pure (WorldPayloads (Map.delete payload owners) updated,payloadDelta facts bodies updated)

payloadDelta :: WorldInputFacts -> RetainedBodies -> RetainedBodies -> (Integer,Int)
payloadDelta facts larger smaller =
  let (metadata,entries) = payloadMetadataCharge (worldInputCharges facts)
  in (metadata + retainedBodyBytes larger - retainedBodyBytes smaller, entries)

-- A single World must fit on its own, even if all siblings are evicted.
worldInputsRetainedCharge :: WorldInputFacts -> (Integer,Int)
worldInputsRetainedCharge facts =
  let WorldInputCharges (bytes,entries) (shared,rows) (sources,files) = worldInputCharges facts
  in (bytes+shared+sources+requestInputBytes (worldInputsCustody (worldInputsPayload facts)),entries+rows+files)

-- Each realization owns its demand index. An unchanged successor inherits
-- the payload, while even a changed successor inherits the source lease.
data WorldInputCharges = WorldInputCharges
  { realizationCharge :: !(Integer,Int)
  , payloadMetadataCharge :: !(Integer,Int)
  , capturedSourceCharge :: !(Integer,Int)
  }

worldInputCharges :: WorldInputFacts -> WorldInputCharges
worldInputCharges facts = WorldInputCharges
  (demandBytes,demandEntries)
  (bindingBytes + primaryBytes + lexicalBytes + frontierBytes + rowBytes
    ,requestInputCount custody + bindingEntries + primaryEntries + lexicalEntries + frontierEntries + rowEntries)
  (worldInputsSourceCharge payload)
  where
    payload = worldInputsPayload facts
    custody = worldInputsCustody payload
    (bindingBytes,bindingEntries) = worldInputsBindingCharge payload
    -- Reserve the encoded binding basis again for the NameCache-bound demand
    -- index. Even an empty HAMT charges its encoded root. Each alias adds a
    -- GRE and a reverse-association entry, sharing the binding rows.
    demandBytes = bindingBytes
    demandEntries = 2 * Map.size (worldInputsBindings facts)
    (primaryBytes,primaryEntries) = worldPrimaryRetainedCharge (worldInputsPrimary payload)
    (lexicalBytes,lexicalEntries) = worldLexicalCharge (worldInputsLexicalSurface facts)
    VerifiedWorldFrontier _ _ _ _ (frontierBytes,frontierEntries) = worldInputsFrontier payload
    (rowBytes,rowEntries) = worldInputsRowCharge payload

data CapturedWorldSources = CapturedWorldSources
  { worldSourceOrigin :: BS.ByteString
  , worldSourceDomainSha256 :: BS.ByteString
  , worldSourceRoots :: [WorldSourceRoot]
  }

newtype WorldSourceRoot = WorldSourceRoot { worldSourceFiles :: Map.Map FilePath BS.ByteString }

-- Only a selected acquired source row can prevent an absence result.
-- The hint grants no HPT hydration or source replay; captured source/version
-- resolution remains with the world module resolver.
-- Equal owner-issued selected-primary roots select the same compiler rows.
-- The opaque runtime commitment remains independent of this projection.
worldInputsSamePrimary :: WorldInputFacts -> WorldInputFacts -> Bool
worldInputsSamePrimary left right = case (frontier left,frontier right) of
  (VerifiedWorldFrontier _ _ _ [a,_,_] _,VerifiedWorldFrontier _ _ _ [b,_,_] _) -> a == b
  _ -> False
  where frontier = worldInputsFrontier . worldInputsPayload

worldInputsSourceModuleHints :: WorldInputFacts -> Set.Set String
worldInputsSourceModuleHints facts = Set.fromList
  [exactModule iface
  | association <- Map.elems (worldSelectedPrimary facts)
  , ScopeInterfaceInput (iface,_,_) (ModuleInterfaceEvidence proof) <- [worldPrimaryRow association]
  , isSourceOriginal (canonicalOrigin proof)]

data WorldInputsFailureCause = WorldInputsUnavailable | WorldInputsCorrupt deriving (Eq,Show)
data WorldInputsFailure = WorldInputsFailure WorldInputsFailureCause String deriving Show
instance Exception WorldInputsFailure

data OfferedWorldInputs = OfferedWorldInputs BS.ByteString FilePath BS.ByteString BS.ByteString
  [OfferedWorldRow] [OfferedWorldRow] [(WorldArtifactBinding,OfferedWorldRow)]
  InputAcquisition BS.ByteString BS.ByteString [(BS.ByteString,BS.ByteString)]

type OfferedWorldRow = ((InterfaceRow,ParsedInterfaceEvidence),BS.ByteString)

data WorldRestoration = WorldRestoration BS.ByteString BS.ByteString BS.ByteString BS.ByteString
  Word64 BS.ByteString BS.ByteString BS.ByteString

worldCorrupt :: String -> IO a
worldCorrupt = throwIO . WorldInputsFailure WorldInputsCorrupt

-- The same input owner supplies retained immutable content. Acquisition does
-- not mutate its decoder or publish a selected HPT from these custody rows.
readWorldInputsWithOwner :: ExactInputOwner -> FilePath -> IO WorldInputFacts
readWorldInputsWithOwner (ExactInputOwner _ state) path = acquire `catch` classify
  where
    text = E.encodeString . T.pack
    classify (failure :: IOException) = throwIO (WorldInputsFailure
      (if isUserError failure then WorldInputsCorrupt else WorldInputsUnavailable) (show failure))
    acquire = do
      unless (isAbsolute path) (worldCorrupt "world descriptor path must be absolute")
      limit <- requestCaptureByteLimit
      let bound = fromInteger (min limit (toInteger (maxBound :: Int) - 1))
      ((offered,sourceBytes),_envelope) <- captureRequestInputs Nothing $ \readInput -> do
        bytes <- readInput path bound
        offered@(OfferedWorldInputs _ sourcePath _ _ _ _ _ _ _ _ _) <-
          decodeWorldBytes (decodeWorldInputs (BS.length bytes)) bytes
        sourceBytes <- readInput sourcePath bound
        pure (offered,sourceBytes)
      let OfferedWorldInputs restoration _sourcePath producer profile baseRows visibleRows dependencyRows acquisition visibility primary blocks = offered
      WorldRestoration expectedPrimary domainSeal expectedProducer expectedProfile expectedScope associationRoot expectedBindings lexicalRoot <-
        decodeWorldBytes decodeWorldRestoration restoration
      (bindingScope,bindingRoot) <- decodeWorldBytes decodeWorldBindingRoot visibility
      -- Rust derives this frontier from the actual acquired role owner. The
      -- full runtime Context is an opaque commitment, not compiler input.
      frontier <- verifyWorldBlocks [associationRoot,bindingRoot,lexicalRoot] blocks
      sources <- either worldCorrupt pure (decodeWorldSources sourceBytes)
      let canonicalRestoration = toStrictByteString (E.encodeListLen 10 <> text "TPCWREST" <> E.encodeWord 6
            <> E.encodeBytes expectedPrimary <> E.encodeBytes domainSeal <> E.encodeBytes expectedProducer
            <> E.encodeBytes expectedProfile <> E.encodeWord64 expectedScope
            <> E.encodeBytes associationRoot <> E.encodeBytes expectedBindings <> E.encodeBytes lexicalRoot)
      unless (restoration == canonicalRestoration && primary == associationRoot && producer == expectedProducer && profile == expectedProfile
          && bindingScope == expectedScope && bindingRoot == expectedBindings && worldSourceDomainSha256 sources == domainSeal)
        (worldCorrupt "world restoration differs from captured source, profile, context or roots")
      (admitted,custody,users) <- admitWorldRows state producer acquisition (baseRows ++ visibleRows ++ map snd dependencyRows)
      base <- worldRowsByOwner (take (length baseRows) admitted)
      visible <- worldRowsByOwner (take (length visibleRows) (drop (length baseRows) admitted))
      dependencies <- indexWorldDependencies (map fst dependencyRows) (drop (length baseRows + length visibleRows) admitted)
      let pairs rows = [(offered,input) | WorldAdmittedRow offered input _ _ _ <- Map.elems rows]
      primaryFacts <- readWorldPrimary frontier associationRoot producer (pairs base)
      lexical <- readWorldLexicalSurface frontier lexicalRoot primaryFacts
      (bindings,bindingCharge) <- readWorldBindings frontier bindingRoot producer (pairs visible)
      verified <- retainVerifiedWorldFrontier [associationRoot,bindingRoot,lexicalRoot] frontier
      bindingRows <- retainWorldBindingRows frontier producer visible bindings
      dependencyFacts <- establishWorldDependencies dependencies bindingRows
      rowCharge <- foldM (\charge (WorldAdmittedRow _ _ _ more _) -> checkedWorldCharge charge more)
        (64 * toInteger (length dependencyRows),length dependencyRows) admitted
      let identity = SHA.hash restoration
          sourceEntries = toInteger (length (worldSourceRoots sources))
            + sum [toInteger (Map.size files) | WorldSourceRoot files <- worldSourceRoots sources]
      when (sourceEntries > toInteger (maxBound :: Int)) (worldCorrupt "compiler world source count exceeds host range")
      owner <- newUnique
      let facts = WorldInputFacts (hexBytes identity) identity $ WorldInputPayload owner
            (worldCompilerIdentity domainSeal producer profile bindingScope associationRoot bindingRoot lexicalRoot) producer profile sources
            base visible dependencyFacts (worldVisibleSemantic visible) custody users verified
            (toInteger (BS.length sourceBytes),fromInteger sourceEntries) rowCharge bindingRows
            (Map.fromListWith (+) [(semantic,n) | (_,semantic,_,n) <- Map.elems bindingRows])
            bindingScope bindings bindingCharge primaryFacts lexical
      validateWorldInputFacts facts
      pure facts

-- Row admission captures only the row parts. Transport descriptors and source
-- envelopes never enter successor custody, and canonical proofs retain only
-- their own sealed bodies through the existing proof owner.
admitWorldRows :: MVar RetainedOriginalInputs -> BS.ByteString -> InputAcquisition -> [OfferedWorldRow]
  -> IO ([WorldAdmittedRow],RequestOriginalInputs,Map.Map FilePath Int)
admitWorldRows state producer acquisition offered = do
  images <- case acquisition of
    ContinueOwnedOriginals values -> pure values
    FreshFiles -> worldCorrupt "world descriptor requires owned original acquisition"
  -- Available custody can include historical originals unrelated to the
  -- selected semantic rows. Only those rows select images for capture; passive
  -- images neither authorize types nor require access to their DATA endpoints.
  selectedParts <- mapM (selectWorldRowParts producer images) offered
  (available,bodies) <- if null offered then pure (emptyCapturedOriginalContent,emptyRetainedBodies) else do
    RetainedOriginalInputs (OriginalImages _ content _) _ _ (WorldReservation _ bodies) _ <- readMVar state
    pure (content,bodies)
  originals <- continueWithRetainedBodies bodies available (concat selectedParts)
  let capturedBodies = requestInputBodies originals
  (rows,_) <- withCapturedRequestInputTokens originals $ \readToken -> do
    let verified artifact cap sha = do
          token <- readToken artifact cap
          either worldCorrupt pure (checkArtifactSeal sha token)
          pure (artifactBytes token)
    forM offered $ \entry@((row@(iface,packages,packageSha),evidence),_) -> do
      _ <- verified (exactPath iface) (32 * 1024 * 1024) (exactSha256 iface)
      packageBytes <- verified packages (4 * 1024 * 1024) packageSha
      packageFacts <- decodeCapturedPackageImportsWithTiming iface packageBytes >>= either worldCorrupt pure
      admitted <- case evidence of
        ParsedModuleEvidence descriptor -> do
          proof <- validateCanonicalRowUsing verified (readCertificateWith (\artifact cap -> artifactBytes <$> readToken artifact cap))
            (hexBytes producer) row descriptor
          forM_ (descriptorCore descriptor) $ \core -> do
            _ <- verified (canonicalCorePath core) (32 * 1024 * 1024) (canonicalCoreSha256 core)
            pure ()
          pure (ModuleInterfaceEvidence (bindCanonicalBodies capturedBodies proof))
        ParsedJoinEvidence -> pure LexicalJoinEvidence
        ParsedValueEvidence -> pure CheckedValueEvidence
      semantic <- toStrictByteString <$> worldSemanticRowEncoding producer entry
      let charge = (sum [toInteger (BS.length (TE.encodeUtf8 (T.pack path))) + toInteger (length sha)
            | (path,sha) <- worldOfferedSeals entry] + toInteger (BS.length semantic),1)
      pure (WorldAdmittedRow entry (ScopeInterfaceInput row admitted) semantic charge packageFacts)
  let users = Map.fromListWith (+) [(path,1) | entry <- offered, (path,_) <- worldOfferedSeals entry]
  selected <- forM (Map.keys users) $ \path -> do
    body <- maybe (worldCorrupt "world row part lost its captured body") pure (Map.lookup path capturedBodies)
    pure (path,body)
  (_,empty) <- captureRequestInputs Nothing (const (pure ()))
  custody <- either worldCorrupt pure (transferRequestInputBodies selected empty)
  pure (rows,custody,users)

worldOfferedSeals :: OfferedWorldRow -> [(FilePath,String)]
worldOfferedSeals (((iface,packages,packageSha),evidence),_) =
  [(exactPath iface,exactSha256 iface),(packages,packageSha)] ++ case evidence of
    ParsedModuleEvidence descriptor ->
      [(descriptorCertificatePath descriptor,descriptorCertificateSha256 descriptor)]
      ++ [(canonicalCorePath core,canonicalCoreSha256 core) | core <- maybe [] pure (descriptorCore descriptor)]
    _ -> []

decodeWorldDependencyRows :: Int -> Decoder s [(WorldArtifactBinding,OfferedWorldRow)]
decodeWorldDependencyRows bytes = do
  rows <- bounded bytes (array 2 >> ((,) <$> decodeWorldBinding <*> (array 2 >> ((,) <$> decodeInterfaceRow <*> rawWorldDigest))))
  worldStrictlyOrdered "compiler world dependency rows are duplicate or unsorted" (map fst rows)
  pure rows

decodeWorldDependencyChanges :: Int -> Decoder s [(WorldArtifactBinding,Maybe OfferedWorldRow)]
decodeWorldDependencyChanges bytes = do
  rows <- bounded bytes $ do
    array 2
    binding <- decodeWorldBinding
    token <- peekTokenType
    row <- if token == TypeNull then decodeNull >> pure Nothing
      else Just <$> (array 2 >> ((,) <$> decodeInterfaceRow <*> rawWorldDigest))
    pure (binding,row)
  worldStrictlyOrdered "compiler world dependency edits are duplicate or unsorted" (map fst rows)
  pure rows

indexWorldDependencies :: [WorldArtifactBinding] -> [WorldAdmittedRow] -> IO (Map.Map WorldArtifactBinding WorldAdmittedRow)
-- The manifest commits the binding-to-semantic association. Artifact IDs are
-- issuer facts, not hashes of the receiving physical interface or image.
indexWorldDependencies keys rows = do
  unless (length keys == length rows && Set.size (Set.fromList keys) == length keys)
    (worldCorrupt "compiler world dependency binding census differs from admitted rows")
  pure (Map.fromList (zip keys rows))

-- Each row fact owns one complete TYPE closure. Historical versions may share
-- an owner across different products; within a product the owner is exact.
validateWorldBindingManifest :: Map.Map WorldArtifactBinding WorldAdmittedRow -> WorldBindingRow -> IO ()
validateWorldBindingManifest dependencies = validateWorldBindingManifestWith (`Map.lookup` dependencies)

validateWorldBindingManifestWith :: (WorldArtifactBinding -> Maybe WorldAdmittedRow) -> WorldBindingRow -> IO ()
validateWorldBindingManifestWith dependency binding = do
  let manifest = worldBindingDependencyManifest binding
      leaf = worldBindingLeafBinding binding
      (artifact,_,_) = worldBindingRowInterface binding
      leafOwner = (exactUnit artifact,exactModule artifact)
  selected <- forM (Map.toAscList manifest) $ \(key,semantic) -> do
    when (key == leaf) (worldCorrupt "compiler world dependency manifest repeats its leaf")
    row@(WorldAdmittedRow _ (ScopeInterfaceInput input _) expected _ _) <-
      maybe (worldCorrupt "compiler world dependency manifest lacks its admitted binding") pure (dependency key)
    unless (semantic == expected) (worldCorrupt "compiler world dependency semantic association differs")
    pure (rowOwner input,(key,row))
  let byOwner = Map.fromList selected
  unless (Map.size byOwner == length selected && Map.notMember leafOwner byOwner)
    (worldCorrupt "compiler world dependency manifest repeats an interface owner")
  let walk seen [] = pure seen
      walk seen (key:rest)
        | key `Set.member` seen = walk seen rest
        | key == leafOwner = walk (Set.insert key seen) (exactRequirements artifact ++ rest)
        | otherwise = case Map.lookup key byOwner of
            Nothing -> worldCorrupt "compiler world dependency closure misses a required interface owner"
            Just (_,WorldAdmittedRow _ (ScopeInterfaceInput (iface,_,_) _) _ _ _) ->
              walk (Set.insert key seen) (exactRequirements iface ++ rest)
  reached <- walk Set.empty [leafOwner]
  unless (Set.delete leafOwner reached == Map.keysSet byOwner)
    (worldCorrupt "compiler world dependency manifest contains unreachable interfaces")

establishWorldDependencies :: Map.Map WorldArtifactBinding WorldAdmittedRow
  -> Map.Map BS.ByteString (WorldBindingRow,BS.ByteString,Integer,Int)
  -> IO (Map.Map WorldArtifactBinding WorldDependencyEntry)
establishWorldDependencies dependencies rows = do
  forM_ (Map.elems rows) $ \(row,_,_,_) -> validateWorldBindingManifest dependencies row
  counts <- foldM add Map.empty [key | (row,_,_,_) <- Map.elems rows,key <- Map.keys (worldBindingDependencyManifest row)]
  unless (Map.keysSet counts == Map.keysSet dependencies)
    (worldCorrupt "compiler world dependency row census differs from live row facts")
  pure (Map.intersectionWith WorldDependencyEntry dependencies counts)
  where
    add counts key = do
      let count = Map.findWithDefault 0 key counts
      when (count == maxBound) (worldCorrupt "compiler world dependency references exceed host range")
      pure (Map.insert key (count+1) counts)

-- The changed alias set identifies net row-CID transitions. Retiring one alias
-- and adding another of the same CID leaves dependency ownership unchanged.
advanceWorldDependencies :: Map.Map WorldArtifactBinding WorldDependencyEntry
  -> Map.Map WorldArtifactBinding WorldAdmittedRow
  -> [(WorldArtifactBinding,Maybe OfferedWorldRow)]
  -> Map.Map BS.ByteString (WorldBindingRow,BS.ByteString,Integer,Int)
  -> Map.Map BS.ByteString (WorldBindingRow,BS.ByteString,Integer,Int)
  -> Set.Set BS.ByteString
  -> IO (Map.Map WorldArtifactBinding WorldDependencyEntry,[WorldAdmittedRow],[WorldAdmittedRow])
advanceWorldDependencies original incoming edits previous next touched = do
  let retired = Map.difference (Map.restrictKeys previous touched) next
      inserted = Map.difference (Map.restrictKeys next touched) previous
      editMap = Map.fromList edits
      candidate key = case Map.lookup key editMap of
        Just Nothing -> Nothing
        Just (Just _) -> Map.lookup key incoming
        Nothing -> case Map.lookup key original of
          Just (WorldDependencyEntry row _) -> Just row
          Nothing -> Nothing
  forM_ edits $ \(key,replacement) -> case replacement of
    Nothing -> unless (Map.member key original)
      (worldCorrupt "compiler world removes an absent dependency binding")
    Just _ -> do
      unless (Map.member key incoming) (worldCorrupt "compiler world dependency edit lacks its admitted input")
      when (Map.member key original) (worldCorrupt "compiler world replaces a live dependency binding")
  forM_ (Map.elems inserted) $ \(row,_,_,_) -> validateWorldBindingManifestWith candidate row
  let deltas = Map.fromListWith (+)
        ([(key,-1 :: Integer) | (row,_,_,_) <- Map.elems retired,key <- Map.keys (worldBindingDependencyManifest row)]
        ++ [(key,1) | (row,_,_,_) <- Map.elems inserted,key <- Map.keys (worldBindingDependencyManifest row)])
  (counts,required) <- foldM change (original,Map.empty) (Map.toAscList deltas)
  unless (Map.fromList [(key,isJust row) | (key,row) <- edits] == required)
    (worldCorrupt "compiler world dependency edits differ from net live row-CID transitions")
  let removed = [row | (key,Nothing) <- edits,Just (WorldDependencyEntry row _) <- [Map.lookup key original]]
      added = [row | (key,Just _) <- edits,Just row <- [Map.lookup key incoming]]
  pure (counts,removed,added)
  where
    change (rows,required) (key,delta) = do
      let before = maybe 0 (\(WorldDependencyEntry _ count) -> toInteger count) (Map.lookup key original)
          after = before+delta
      unless (after >= 0 && after <= toInteger (maxBound :: Int))
        (worldCorrupt "compiler world dependency reference count exceeds host range")
      case (before > 0,after > 0) of
        (False,True) -> do
          row <- maybe (worldCorrupt "compiler world new dependency lacks transport") pure (Map.lookup key incoming)
          pure (Map.insert key (WorldDependencyEntry row (fromInteger after)) rows,Map.insert key True required)
        (True,False) -> pure (Map.delete key rows,Map.insert key False required)
        (True,True) -> case Map.lookup key rows of
          Just (WorldDependencyEntry row _) -> pure (Map.insert key (WorldDependencyEntry row (fromInteger after)) rows,required)
          Nothing -> worldCorrupt "compiler world dependency count lost its owner"
        (False,False) -> pure (rows,required)

worldRowsByOwner :: [WorldAdmittedRow] -> IO (Map.Map InterfaceOwner WorldAdmittedRow)
worldRowsByOwner rows = foldM insert Map.empty rows
  where
    insert indexed value@(WorldAdmittedRow ((row,_),_) _ _ _ _) = do
      when (Map.member (rowOwner row) indexed) (worldCorrupt "compiler world repeats an acquired row owner")
      pure (Map.insert (rowOwner row) value indexed)

worldVisibleSemantic :: Map.Map InterfaceOwner WorldAdmittedRow -> Map.Map BS.ByteString ScopeInterfaceInput
worldVisibleSemantic rows = Map.fromList
  [(semantic,input) | WorldAdmittedRow _ input semantic _ _ <- Map.elems rows]

checkedWorldCharge :: (Integer,Int) -> (Integer,Int) -> IO (Integer,Int)
checkedWorldCharge (bytes,entries) (more,count) = do
  let next = toInteger entries + toInteger count
  unless (bytes + more >= 0 && next >= 0 && next <= toInteger (maxBound :: Int))
    (worldCorrupt "compiler world retained charge exceeds host range")
  pure (bytes + more,fromInteger next)

validateWorldInputFacts :: WorldInputFacts -> IO ()
validateWorldInputFacts facts = do
  when (any (`Map.member` worldInputsBindings facts) (worldLexicalUnavailableValues (worldInputsLexicalSurface facts)))
    (worldCorrupt "World value is both visible and unavailable")
  let payload = worldInputsPayload facts
      custody = worldInputsCustody payload
      VerifiedWorldFrontier _ _ _ _ frontier = worldInputsFrontier payload
      charges = [(requestInputBytes custody,requestInputCount custody),worldInputsBindingCharge payload
        ,worldPrimaryRetainedCharge (worldInputsPrimary payload),worldLexicalCharge (worldInputsLexicalSurface facts)
        ,frontier,worldInputsSourceCharge payload,worldInputsRowCharge payload
        ,(fst (worldInputsBindingCharge payload),0)]
      demandEntries = 2 * toInteger (Map.size (worldInputsBindings facts))
  (bytes,entries) <- foldM checkedWorldCharge (0,0) charges
  unless (toInteger entries + demandEntries <= toInteger (maxBound :: Int))
    (worldCorrupt "compiler world retained entry count exceeds host range")
  limit <- requestCaptureByteLimit
  let backing = requestInputBytes custody + fst frontier
        + fst (worldInputsSourceCharge payload) + fst (worldInputsRowCharge payload)
  when (backing > limit)
    (worldCorrupt ("compiler world captured backing exceeds receiving byte budget: observed " ++ show backing ++ ", limit " ++ show limit))
  _ <- evaluate bytes
  pure ()

-- The wire describes exact next facts. Lineage is checked by the surrounding
-- held-world request owner, independently of this immutable reconstruction.
readWorldSuccessorWithOwner :: ExactInputOwner -> WorldInputFacts -> FilePath -> IO WorldSuccessorInputs
readWorldSuccessorWithOwner (ExactInputOwner _ state) previous path = acquire `catch` classify
  where
    classify (failure :: IOException) = throwIO (WorldInputsFailure
      (if isUserError failure then WorldInputsCorrupt else WorldInputsUnavailable) (show failure))
    acquire = do
      unless (isAbsolute path) (worldCorrupt "world successor descriptor path must be absolute")
      limit <- requestCaptureByteLimit
      let bound = fromInteger (min limit (toInteger (maxBound :: Int)-1))
      (offered,_) <- captureRequestInputs Nothing $ \readInput -> do
        bytes <- readInput path bound
        decodeWorldBytes (decodeWorldSuccessor (BS.length bytes)) bytes
      let OfferedWorldSuccessor restoration blocks primaryChanges visibleChanges dependencyChanges acquisition = offered
      WorldRestoration primary domainSeal producer profile scope associations bindings lexicalRoot <-
        decodeWorldBytes decodeWorldRestoration restoration
      let canonical = encodeWorldRestoration primary domainSeal producer profile scope associations bindings lexicalRoot
      unless (restoration == canonical && producer == worldInputsProducer previous
          && profile == worldInputsProfile previous && scope == worldInputsBindingScope previous
          && domainSeal == worldSourceDomainSha256 (worldInputsSources previous))
        (worldCorrupt "world successor differs from captured source, profile, producer or scope")
      let prior = worldInputsPayload previous
          VerifiedWorldFrontier _ _ _ oldRoots _ = worldInputsFrontier prior
      (oldAssociations,oldBindings,oldLexical) <- case oldRoots of
        [a,b,c] -> pure (a,b,c)
        _ -> worldCorrupt "world predecessor lost its fixed semantic roots"
      verified <- advanceVerifiedWorldFrontier (worldInputsFrontier prior)
        [associations,bindings,lexicalRoot] blocks
      let frontier = worldFrontierBodies verified
          -- Old changed HAMT paths remain available only during comparison.
          comparison = foldl' (\allBlocks (cid,_) -> case Map.lookup cid frontier of
            Just body -> Map.insert cid body allBlocks
            Nothing -> allBlocks) (worldFrontierBodies (worldInputsFrontier prior)) blocks
      (newRows,incoming,_) <- admitWorldRows state producer acquisition
        ([row | (_,Just row) <- primaryChanges ++ visibleChanges] ++ [row | (_,Just row) <- dependencyChanges])
      let (primaryAdmitted,otherAdmitted) = splitAt (length [() | (_,Just _) <- primaryChanges]) newRows
          (visibleAdmitted,dependencyAdmitted) = splitAt (length [() | (_,Just _) <- visibleChanges]) otherAdmitted
      dependencyIncoming <- indexWorldDependencies [key | (key,Just _) <- dependencyChanges] dependencyAdmitted
      (base,removedBase,addedBase) <- applyWorldRows (worldInputsBaseRows prior) primaryChanges primaryAdmitted
      (visible,removedVisible,addedVisible) <- applyWorldRows (worldInputsVisibleRows prior) visibleChanges visibleAdmitted
      let semantic = foldl' (\rows (WorldAdmittedRow _ _ key _ _) -> Map.delete key rows)
            (worldInputsVisibleSemantic prior) removedVisible
          nextSemantic = foldl' (\rows (WorldAdmittedRow _ input key _ _) -> Map.insert key input rows) semantic addedVisible
      (aliasChanges,nodeCharge) <- worldHamtChanges comparison oldBindings bindings
        (T.unpack <$> worldBindingText) (E.encodeString . T.pack) decodeWorldBindingValue
      (nextBindings,nextRows,semanticUsers,bindingCharge) <- applyWorldBindings frontier nextSemantic
        (worldInputsBindings previous) (worldInputsBindingRows prior) (worldInputsBindingSemanticUsers prior) (worldInputsBindingCharge prior)
        nodeCharge aliasChanges
      validateChangedVisibleRows nextSemantic (worldInputsBindingRows prior) nextRows semanticUsers removedVisible addedVisible aliasChanges
      let changedCIDs = Set.fromList [cid | (before,after) <- Map.elems aliasChanges
            ,(_,_,_,_,cid) <- maybe [] pure before ++ maybe [] pure after]
      (dependencyFacts,removedDependencies,addedDependencies) <- advanceWorldDependencies
        (worldInputsDependencyRows prior) dependencyIncoming dependencyChanges
        (worldInputsBindingRows prior) nextRows changedCIDs
      let removed = removedBase ++ removedVisible ++ removedDependencies
          added = addedBase ++ addedVisible ++ addedDependencies
      (custody,users) <- editWorldCustody (worldInputsCustody prior) (worldInputsCustodyUsers prior)
        incoming removed added
      rowCharge <- foldM (\cost (WorldAdmittedRow _ _ _ (bytes,count) _) -> checkedWorldCharge cost (-bytes,-count))
        (worldInputsRowCharge prior) removed
        >>= \cost -> checkedWorldCharge cost
          (64 * toInteger (length addedDependencies-length removedDependencies),length addedDependencies-length removedDependencies)
        >>= \cost -> foldM (\next (WorldAdmittedRow _ _ _ charge _) -> checkedWorldCharge next charge) cost added
      primaryFacts <- advanceWorldPrimary comparison oldAssociations associations
        (worldInputsPrimary prior) base removedBase addedBase
      lexical <- if lexicalRoot == oldLexical && associations == oldAssociations
        then pure (worldInputsLexicalSurface previous)
        else readWorldLexicalSurface frontier lexicalRoot primaryFacts
      -- Preserve the predecessor object itself only after checking the full
      -- acquisition and all three roots. An empty block delta alone can
      -- redirect a root to another already held block.
      payload <- if oldRoots == [associations,bindings,lexicalRoot] && null blocks
          && null primaryChanges && null visibleChanges && null dependencyChanges
        then pure prior
        else do
          owner <- newUnique
          pure (WorldInputPayload owner
            (worldCompilerIdentity domainSeal producer profile scope associations bindings lexicalRoot) producer profile (worldInputsSources previous)
            base visible dependencyFacts nextSemantic custody users verified (worldInputsSourceCharge prior) rowCharge nextRows semanticUsers
            scope nextBindings bindingCharge primaryFacts lexical)
      let identity = SHA.hash restoration
          facts = WorldInputFacts (hexBytes identity) identity payload
      validateWorldInputFacts facts
      timing <- readTimingEnabled
      emitCount timing "world.successor.changed_aliases" (toInteger (Map.size aliasChanges))
      emitCount timing "world.successor.changed_rows" (toInteger (length removed + length added))
      pure (WorldSuccessorInputs facts (Map.keysSet aliasChanges))

encodeWorldRestoration :: BS.ByteString -> BS.ByteString -> BS.ByteString -> BS.ByteString
  -> Word64 -> BS.ByteString -> BS.ByteString -> BS.ByteString -> BS.ByteString
encodeWorldRestoration primary domain producer profile scope associations bindings lexical =
  toStrictByteString (E.encodeListLen 10 <> E.encodeString "TPCWREST" <> E.encodeWord 6
    <> E.encodeBytes primary <> E.encodeBytes domain <> E.encodeBytes producer <> E.encodeBytes profile
    <> E.encodeWord64 scope <> E.encodeBytes associations <> E.encodeBytes bindings <> E.encodeBytes lexical)

-- A semantic compiler identity deliberately excludes the opaque full runtime
-- commitment. Every request, reservation and END still uses worldInputsIdentity.
worldCompilerIdentity :: BS.ByteString -> BS.ByteString -> BS.ByteString -> Word64
  -> BS.ByteString -> BS.ByteString -> BS.ByteString -> BS.ByteString
worldCompilerIdentity domain producer profile scope primary bindings lexical =
  SHA.hash (toStrictByteString (E.encodeListLen 8 <> E.encodeString "TPCWINPUT1"
    <> E.encodeBytes domain <> E.encodeBytes producer <> E.encodeBytes profile
    <> E.encodeWord64 scope <> E.encodeBytes primary <> E.encodeBytes bindings <> E.encodeBytes lexical))

data OfferedWorldSuccessor = OfferedWorldSuccessor BS.ByteString [(BS.ByteString,BS.ByteString)]
  [(InterfaceOwner,Maybe OfferedWorldRow)] [(InterfaceOwner,Maybe OfferedWorldRow)]
  [(WorldArtifactBinding,Maybe OfferedWorldRow)] InputAcquisition

decodeWorldSuccessor :: Int -> Decoder s OfferedWorldSuccessor
decodeWorldSuccessor payloadBytes = do
  array 7
  magic <- string
  unless (magic == "TPCWSUCC6") (fail "unsupported compiler world successor")
  restoration <- decodeBytes
  blocks <- bounded payloadBytes (array 2 >> ((,) <$> decodeBytes <*> decodeBytes))
  primary <- changes
  visible <- changes
  dependencies <- decodeWorldDependencyChanges payloadBytes
  acquisition <- decodeInputAcquisition
  pure (OfferedWorldSuccessor restoration blocks primary visible dependencies acquisition)
  where
    changes = do
      rows <- bounded payloadBytes $ do
        array 3
        key <- (,) <$> nonempty <*> nonempty
        token <- peekTokenType
        row <- if token == TypeNull then decodeNull >> pure Nothing
          else Just <$> (array 2 >> ((,) <$> decodeInterfaceRow <*> rawWorldDigest))
        forM_ row $ \((input,_),_) -> unless (rowOwner input == key)
          (fail "compiler world row edit has another owner")
        pure (key,row)
      unique "compiler world row edits" (map fst rows)
      pure rows

applyWorldRows :: Map.Map InterfaceOwner WorldAdmittedRow -> [(InterfaceOwner,Maybe OfferedWorldRow)]
  -> [WorldAdmittedRow] -> IO (Map.Map InterfaceOwner WorldAdmittedRow,[WorldAdmittedRow],[WorldAdmittedRow])
applyWorldRows original changes admitted = do
  incoming <- worldRowsByOwner admitted
  foldM (edit incoming) (original,[],[]) changes
  where
    edit incoming (rows,removed,added) (key,replacement) = do
      let before = Map.lookup key rows
      after <- case replacement of
        Nothing -> do
          when (isNothing before) (worldCorrupt "compiler world removes an absent row owner")
          pure Nothing
        Just _ -> Just <$> maybe (worldCorrupt "compiler world row edit lost its admitted input") pure (Map.lookup key incoming)
      case (before,after) of
        -- Physical aliases do not replace immutable semantic facts. Retain the
        -- existing correlated row and its sealed bodies when its image agrees.
        (Just (WorldAdmittedRow _ _ old _ _),Just (WorldAdmittedRow _ _ new _ _)) | old == new -> pure (rows,removed,added)
        _ -> pure (maybe (Map.delete key rows) (\row -> Map.insert key row rows) after
          ,maybe removed (:removed) before,maybe added (:added) after)

editWorldCustody :: RequestOriginalInputs -> Map.Map FilePath Int -> RequestOriginalInputs
  -> [WorldAdmittedRow] -> [WorldAdmittedRow] -> IO (RequestOriginalInputs,Map.Map FilePath Int)
editWorldCustody original users incoming removed added = do
  (released,remaining) <- foldM release (original,users)
    [path | WorldAdmittedRow offered _ _ _ _ <- removed,(path,_) <- worldOfferedSeals offered]
  foldM acquire (released,remaining)
    [(path,sha) | WorldAdmittedRow offered _ _ _ _ <- added,(path,sha) <- worldOfferedSeals offered]
  where
    release (custody,counts) path = case Map.lookup path counts of
      Just 1 -> do
        next <- either worldCorrupt pure (editDirectRequestInputBodies [(path,Nothing)] custody)
        pure (next,Map.delete path counts)
      Just n | n > 1 -> pure (custody,Map.insert path (n-1) counts)
      _ -> worldCorrupt "compiler world row part has no custody reference"
    acquire (custody,counts) (path,sha) = do
      body <- capturedRequestInputToken incoming path sha
      case Map.lookup path counts of
        Nothing -> do
          next <- either worldCorrupt pure (editDirectRequestInputBodies [(path,Just body)] custody)
          pure (next,Map.insert path 1 counts)
        Just n -> do
          _ <- capturedRequestInputToken custody path sha
          when (n == maxBound) (worldCorrupt "compiler world row part references exceed host range")
          pure (custody,Map.insert path (n+1) counts)

applyWorldBindings :: Map.Map BS.ByteString BS.ByteString -> Map.Map BS.ByteString ScopeInterfaceInput
  -> Map.Map String WorldBinding -> Map.Map BS.ByteString (WorldBindingRow,BS.ByteString,Integer,Int)
  -> Map.Map BS.ByteString Int -> (Integer,Int) -> (Integer,Int)
  -> Map.Map String (Maybe (SymbolIdentity,Word64,Word64,Word64,BS.ByteString),Maybe (SymbolIdentity,Word64,Word64,Word64,BS.ByteString))
  -> IO (Map.Map String WorldBinding,Map.Map BS.ByteString (WorldBindingRow,BS.ByteString,Integer,Int),Map.Map BS.ByteString Int,(Integer,Int))
applyWorldBindings frontier eligible original retained semanticUsers charge nodeCharge changes = do
  initialCharge <- checkedWorldCharge charge nodeCharge
  (without,rows,uses,cost) <- foldM remove (original,retained,semanticUsers,initialCharge) (Map.toAscList changes)
  foldM insert (without,rows,uses,cost) (Map.toAscList changes)
  where
    remove (bindings,rows,uses,cost) (alias,(before,_)) = do
      unless (fmap worldBindingIdentity (Map.lookup alias bindings) == before)
        (worldCorrupt "compiler world alias delta differs from its predecessor")
      case before of
        Nothing -> pure (bindings,rows,uses,cost)
        Just (_,_,_,_,cid) -> case Map.lookup cid rows of
          Just (row,semantic,bytes,users) -> do
            next <- checkedWorldCharge cost (if users == 1 then (-bytes,-2-Map.size (worldBindingDependencyManifest row)) else (0,-1))
            let kept = if users == 1 then Map.delete cid rows else Map.insert cid (row,semantic,bytes,users-1) rows
            nextUses <- case Map.lookup semantic uses of
              Just 1 -> pure (Map.delete semantic uses)
              Just n | n > 1 -> pure (Map.insert semantic (n-1) uses)
              _ -> worldCorrupt "compiler world binding semantic reference is absent"
            pure (Map.delete alias bindings,kept,nextUses,next)
          Nothing -> worldCorrupt "compiler world alias lost its retained row"
    insert state (_,(_,Nothing)) = pure state
    insert (bindings,rows,uses,cost) (alias,(_,Just value@(_,_,_,generation,cid))) = do
      (binding,semantic,bytes) <- case Map.lookup cid rows of
        Just (row,semantic,bytes,_) -> do
          unless (Map.member semantic eligible) (worldCorrupt "compiler world retained row is no longer visible")
          let (symbol,variable,scope,_,_) = value
              (artifact,_,_) = worldBindingRowInterface row
          unless (sessionModuleString (SessionModule ValMod (Generation generation)) == exactModule artifact)
            (worldCorrupt "compiler world binding generation differs from its checked value owner")
          pure (WorldBinding symbol variable scope generation row,semantic,bytes)
        Nothing -> readChangedWorldBinding frontier eligible value
      let users = maybe 0 (\(_,_,_,n) -> n) (Map.lookup cid rows)
      when (users == maxBound) (worldCorrupt "compiler world row references exceed host range")
      next <- checkedWorldCharge cost (if users == 0 then (bytes,2+Map.size (worldBindingDependencyManifest (worldBindingRow binding))) else (0,1))
      let semanticCount = Map.findWithDefault 0 semantic uses
      when (semanticCount == maxBound) (worldCorrupt "compiler world semantic references exceed host range")
      pure (Map.insert alias binding bindings,Map.insert cid (worldBindingRow binding,semantic,bytes,users+1) rows
        ,Map.insert semantic (semanticCount+1) uses,next)

validateChangedVisibleRows :: Map.Map BS.ByteString ScopeInterfaceInput
  -> Map.Map BS.ByteString (WorldBindingRow,BS.ByteString,Integer,Int)
  -> Map.Map BS.ByteString (WorldBindingRow,BS.ByteString,Integer,Int)
  -> Map.Map BS.ByteString Int -> [WorldAdmittedRow] -> [WorldAdmittedRow]
  -> Map.Map String (Maybe (SymbolIdentity,Word64,Word64,Word64,BS.ByteString),Maybe (SymbolIdentity,Word64,Word64,Word64,BS.ByteString))
  -> IO ()
validateChangedVisibleRows eligible previous retained semanticUsers removed added changes = do
  let changedCIDs = Set.fromList [cid | (before,after) <- Map.elems changes
        ,(_,_,_,_,cid) <- maybe [] pure before ++ maybe [] pure after]
      touched = Set.fromList ([semantic | WorldAdmittedRow _ _ semantic _ _ <- removed ++ added]
        ++ [semantic | cid <- Set.toList changedCIDs,rows <- [previous,retained]
          ,Just (_,semantic,_,_) <- [Map.lookup cid rows]])
      -- One visible semantic row can have several provenance records; check
      -- only rows affected by aliases or transport edits against the new census.
      changedRows = Map.restrictKeys retained changedCIDs
  forM_ (Map.elems changedRows) $ \(_,semantic,_,_) -> unless (Map.member semantic eligible)
    (worldCorrupt "compiler world occurrence references a removed visible row")
  -- Transport-only removal must not leave aliases borrowing that semantic row.
  -- This bounded check is indexed below by the retained semantic user counts.
  forM_ (Set.toList touched) $ \semantic -> do
    let users = Map.findWithDefault 0 semantic semanticUsers
    unless ((users > 0) == Map.member semantic eligible)
      (worldCorrupt "compiler world visible input census differs from occurrence facts")

decodeWorldBytes :: (forall s. Decoder s a) -> BS.ByteString -> IO a
decodeWorldBytes parser bytes = case deserialiseFromBytes parser (BL.fromStrict bytes) of
  Left failure -> worldCorrupt (show failure)
  Right (remaining,value) | BL.null remaining -> pure value
  Right _ -> worldCorrupt "world input has trailing bytes"

-- The existing Materializer issues one fixed CID family. Require its canonical
-- CIDv1/DAG-CBOR/Blake2b-256 framing before hashing; SHA transfer commitments do
-- not independently authenticate the block's content address.
verifyWorldBlock :: (BS.ByteString,BS.ByteString) -> IO ()
verifyWorldBlock (cid,body)
  | not (supportedWorldCID cid) =
      worldCorrupt "unsupported compiler world block CID"
  | Crypto.digestFromByteString (BS.drop 6 cid)
      /= Just (Crypto.hash body :: Crypto.Digest Crypto.Blake2b_256) =
      worldCorrupt "compiler world block CID differs from its body"
  | otherwise = pure ()

supportedWorldCID :: BS.ByteString -> Bool
supportedWorldCID cid = BS.length cid == 38 && BS.take 6 cid == BS.pack [1,0x71,0xa0,0xe4,2,32]

verifyWorldBlocks :: [BS.ByteString] -> [(BS.ByteString,BS.ByteString)] -> IO (Map.Map BS.ByteString BS.ByteString)
verifyWorldBlocks roots blocks = do
  unless (Set.size (Set.fromList (map fst blocks)) == length blocks)
    (worldCorrupt "duplicate compiler world block CID")
  mapM_ verifyWorldBlock blocks
  linked <- forM blocks $ \(cid,body) -> do
    links <- decodeWorldBytes (worldBlockLinks (BS.length body)) body
    pure (cid,links)
  let available = Map.fromList linked
      visit seen pending = case Set.minView pending of
        Nothing -> pure seen
        Just (cid,remaining) | cid `Set.member` seen -> visit seen remaining
        Just (cid,remaining) -> case Map.lookup cid available of
          Nothing -> worldCorrupt "compiler world block child is absent"
          Just children -> visit (Set.insert cid seen) (Set.union children remaining)
  visited <- visit Set.empty (Set.fromList roots)
  unless (visited == Map.keysSet available) (worldCorrupt "compiler world frontier contains unreachable blocks")
  pure (Map.fromList [(BS.copy cid,BS.copy body) | (cid,body) <- blocks])

retainVerifiedWorldFrontier :: [BS.ByteString] -> Map.Map BS.ByteString BS.ByteString -> IO VerifiedWorldFrontier
retainVerifiedWorldFrontier roots bodies = do
  links <- Map.traverseWithKey (\_ body -> decodeWorldBytes (worldBlockLinks (BS.length body)) body) bodies
  let refs = Map.fromListWith (+) ([(cid,1) | cid <- roots]
        ++ [(child,1) | children <- Map.elems links,child <- Set.toList children])
      bytes = sum [toInteger (BS.length cid) + toInteger (BS.length body)
        + toInteger (Set.size children) * 38
        | (cid,body) <- Map.toList bodies,Just children <- [Map.lookup cid links]]
  pure (VerifiedWorldFrontier bodies links refs (map BS.copy roots) (bytes,Map.size bodies))

advanceVerifiedWorldFrontier :: VerifiedWorldFrontier -> [BS.ByteString]
  -> [(BS.ByteString,BS.ByteString)] -> IO VerifiedWorldFrontier
advanceVerifiedWorldFrontier (VerifiedWorldFrontier bodies links refs oldRoots charge) roots offered = do
  unless (Set.size (Set.fromList (map fst offered)) == length offered)
    (worldCorrupt "duplicate compiler world successor block CID")
  blocks <- forM offered $ \block@(cid,body) -> do
    verifyWorldBlock block
    case (Map.lookup cid bodies,Map.lookup cid links) of
      (Just held,Just children) -> pure (BS.copy cid,(held,children))
      _ -> do
        let ownedCID = BS.copy cid
            ownedBody = BS.copy body
        children <- decodeWorldBytes (worldBlockLinks (BS.length ownedBody)) ownedBody
        pure (ownedCID,(ownedBody,children))
  let overlay (nextBodies,nextLinks) (cid,(body,children)) =
        (Map.insert cid body nextBodies,Map.insert cid children nextLinks)
      (available,adjacent) = foldl' overlay (bodies,links) blocks
      blockCharge cid body children =
        (toInteger (BS.length cid) + toInteger (BS.length body) + toInteger (Set.size children) * 38,1)
      add (counts,cost) cid = case Map.lookup cid counts of
        Just count -> do
          when (count == maxBound) (worldCorrupt "compiler world block reference count exceeds host range")
          pure (Map.insert cid (count+1) counts,cost)
        Nothing -> do
          body <- maybe (worldCorrupt "compiler world successor block child is absent") pure (Map.lookup cid available)
          children <- maybe (worldCorrupt "compiler world successor block links are absent") pure (Map.lookup cid adjacent)
          nextCost <- checkedWorldCharge cost (blockCharge cid body children)
          foldM add (Map.insert cid 1 counts,nextCost) (Set.toAscList children)
      remove (nextBodies,nextLinks,counts,cost) cid = case Map.lookup cid counts of
        Just count | count > 1 -> pure (nextBodies,nextLinks,Map.insert cid (count-1) counts,cost)
        Just 1 -> do
          body <- maybe (worldCorrupt "compiler world retired block body is absent") pure (Map.lookup cid nextBodies)
          children <- maybe (worldCorrupt "compiler world retired block links are absent") pure (Map.lookup cid nextLinks)
          let (bytes,entries) = blockCharge cid body children
          nextCost <- checkedWorldCharge cost (-bytes,-entries)
          foldM remove (Map.delete cid nextBodies,Map.delete cid nextLinks,Map.delete cid counts,nextCost)
            (Set.toAscList children)
        _ -> worldCorrupt "compiler world retired block reference is absent"
  -- Add before releasing old roots so unchanged shared branches never cross
  -- zero references and require no traversal or reauthentication.
  (addedRefs,addedCharge) <- foldM add (refs,charge) roots
  (nextBodies,nextLinks,nextRefs,nextCharge) <- foldM remove
    (available,adjacent,addedRefs,addedCharge) oldRoots
  forM_ blocks $ \(cid,_) -> unless (Map.member cid nextRefs)
    (worldCorrupt "compiler world successor contains unreachable blocks")
  timing <- readTimingEnabled
  emitCount timing "world.successor.changed_blocks" (toInteger (length blocks))
  emitCount timing "world.successor.frontier_blocks" (toInteger (Map.size nextBodies))
  emitCount timing "world.successor.frontier_bytes" (fst nextCharge)
  pure (VerifiedWorldFrontier nextBodies nextLinks nextRefs (map BS.copy roots) nextCharge)

-- This data reader uses the same fixed HAMT fold as the owning context maps.
-- It cannot issue a compiler world, scope hold, runtime grant or Ready result.
readWorldStringMap :: BS.ByteString -> [(BS.ByteString,BS.ByteString)] -> IO (Map.Map String String)
readWorldStringMap root blocks = do
  frontier <- verifyWorldBlocks [root] blocks
  worldHamtMap frontier root (T.unpack <$> decodeStringCanonical) (E.encodeString . T.pack)
    (T.unpack <$> decodeStringCanonical)

data WorldHamtPointer value = WorldHamtLink BS.ByteString | WorldHamtBucket [(BS.ByteString,value)]

-- Fixed fvm_ipld_hamt 0.10.6 V3: bit width five, minimum data depth zero,
-- maximum inline bucket three. Keys hash their exact canonical SnapshotKey
-- bytes with SHA256; key/value codecs belong to the selected map's owner.
worldHamtMap :: forall key value. Ord key
  => Map.Map BS.ByteString BS.ByteString -> BS.ByteString
  -> (forall s. Decoder s key) -> (key -> E.Encoding)
  -> (forall s. Decoder s value) -> IO (Map.Map key value)
worldHamtMap frontier root keyDecoder keyEncoder valueDecoder =
  fst <$> worldHamtMapWithCharge frontier root keyDecoder keyEncoder valueDecoder

-- The stored charge is the known encoded backing and actual node count, not
-- exact heap bytes. Callers add decoded records to the SAME input-owner budget.
worldHamtMapWithCharge :: forall key value. Ord key
  => Map.Map BS.ByteString BS.ByteString -> BS.ByteString
  -> (forall s. Decoder s key) -> (key -> E.Encoding)
  -> (forall s. Decoder s value) -> IO (Map.Map key value,(Integer,Int))
worldHamtMapWithCharge frontier root keyDecoder keyEncoder valueDecoder = walk Set.empty Map.empty 0 [(root,[])]
  where
    walk seen facts bytes [] = pure (facts,(bytes,Set.size seen))
    walk seen facts bytes ((cid,route):rest) = do
      when (cid `Set.member` seen) (worldCorrupt "repeated compiler world HAMT node")
      let depth = length route
      when (depth >= 52) (worldCorrupt "compiler world HAMT exceeds SHA256 routing depth")
      body <- maybe (worldCorrupt "compiler world HAMT child is absent") pure (Map.lookup cid frontier)
      pointers <- decodeWorldBytes (worldHamtNode valueDecoder depth) body
      (next,children) <- foldM (pointer route) (facts,[]) pointers
      charged <- evaluate (bytes + toInteger (BS.length body))
      walk (Set.insert cid seen) next charged (children ++ rest)
    pointer route (facts,children) (slot,WorldHamtLink cid) =
      pure (facts,(cid,route ++ [slot]):children)
    pointer route (facts,children) (slot,WorldHamtBucket entries) = do
      next <- foldM (insert (route ++ [slot])) facts entries
      pure (next,children)
    insert route facts (encoded,value) = do
      key <- decodeWorldBytes (worldArray 1 >> keyDecoder) encoded
      unless (toStrictByteString (E.encodeListLen 1 <> keyEncoder key) == encoded)
        (worldCorrupt "noncanonical typed compiler world HAMT key")
      let hashed = SHA.hash encoded
          bucket level = foldl (\n bit -> n * 2 + if testBit (BS.index hashed (bit `div` 8)) (7 - bit `mod` 8) then 1 else 0)
            0 [level*5 .. min 255 (level*5+4)]
      unless (and [bucket level == slot | (level,slot) <- zip [0..] route])
        (worldCorrupt "compiler world HAMT key has another hash route")
      when (Map.member key facts) (worldCorrupt "duplicate typed compiler world HAMT key")
      pure (Map.insert key value facts)

worldHamtNode :: (forall s. Decoder s value) -> Int -> Decoder s [(Int,WorldHamtPointer value)]
worldHamtNode valueDecoder depth = do
  worldArray 2
  bits <- decodeBytesCanonical
  unless (BS.length bits <= 4 && (BS.null bits || BS.head bits /= 0))
    (fail "invalid compiler world HAMT bitmap")
  let bitmap = BS.foldl' (\n byte -> n * 256 + fromIntegral byte) (0 :: Word32) bits
      slots = [slot | slot <- [0..31], testBit bitmap slot]
      width = min 5 (256-depth*5)
  unless (all (< (1 `shiftL` width)) slots) (fail "compiler world HAMT bitmap exceeds routing width")
  count <- decodeListLenCanonical
  unless (count <= 32 && count == popCount bitmap && (depth == 0 || count /= 0))
    (fail "compiler world HAMT pointers differ from bitmap")
  forM slots $ \slot -> do
    token <- peekTokenType
    selected <- case token of
      TypeTag -> WorldHamtLink <$> worldCID
      TypeListLen -> do
        count <- decodeListLenCanonical
        unless (count > 0 && count <= 3) (fail "invalid compiler world HAMT bucket width")
        entries <- replicateM count $ do
          worldArray 2
          (,) <$> decodeBytesCanonical <*> valueDecoder
        unless (and (zipWith (<) (map fst entries) (drop 1 (map fst entries))))
          (fail "duplicate or unsorted compiler world HAMT bucket keys")
        pure (WorldHamtBucket entries)
      _ -> fail "unsupported compiler world HAMT pointer"
    pure (slot,selected)

-- Compare immutable HAMT paths by CID before decoding. Only changed branches
-- produce keyed edits; pointer/bucket transitions decode their bounded subtree.
-- The signed node charge updates the retained index without a whole-map fold.
worldHamtChanges :: forall key value. (Ord key,Eq value)
  => Map.Map BS.ByteString BS.ByteString -> BS.ByteString -> BS.ByteString
  -> (forall s. Decoder s key) -> (key -> E.Encoding) -> (forall s. Decoder s value)
  -> IO (Map.Map key (Maybe value,Maybe value),(Integer,Int))
worldHamtChanges frontier oldRoot newRoot keyDecoder keyEncoder valueDecoder = do
  (changes,(bytes,nodes)) <- compareNodes [] oldRoot newRoot
  unless (nodes >= toInteger (minBound :: Int) && nodes <= toInteger (maxBound :: Int))
    (worldCorrupt "compiler world HAMT delta count exceeds host range")
  pure (changes,(bytes,fromInteger nodes))
  where
    readNode route cid = do
      when (length route >= 52) (worldCorrupt "compiler world HAMT exceeds SHA256 routing depth")
      body <- maybe (worldCorrupt "compiler world HAMT child is absent") pure (Map.lookup cid frontier)
      values <- decodeWorldBytes (worldHamtNode valueDecoder (length route)) body
      pure (Map.fromList values,(toInteger (BS.length body),1 :: Integer))
    keyAt route encoded = do
      key <- decodeWorldBytes (worldArray 1 >> keyDecoder) encoded
      unless (toStrictByteString (E.encodeListLen 1 <> keyEncoder key) == encoded)
        (worldCorrupt "noncanonical typed compiler world HAMT key")
      let hashed = SHA.hash encoded
          bucket level = foldl' (\n bit -> n * 2 + if testBit (BS.index hashed (bit `div` 8)) (7-bit `mod` 8) then 1 else 0)
            0 [level*5 .. min 255 (level*5+4)]
      unless (and [bucket level == slot | (level,slot) <- zip [0..] route])
        (worldCorrupt "compiler world HAMT key has another hash route")
      pure key
    bucket route entries = foldM (\values (encoded,value) -> do
      key <- keyAt route encoded
      when (Map.member key values) (worldCorrupt "duplicate typed compiler world HAMT key")
      pure (Map.insert key value values)) Map.empty entries
    combine values more = do
      unless (Map.null (Map.intersection values more)) (worldCorrupt "duplicate typed compiler world HAMT key")
      pure (Map.union values more)
    flattenPointer _ Nothing = pure (Map.empty,(0,0))
    flattenPointer route (Just (WorldHamtBucket entries)) = do
      values <- bucket route entries
      pure (values,(0,0))
    flattenPointer route (Just (WorldHamtLink cid)) = do
      (pointers,charge) <- readNode route cid
      foldM (\(values,cost) (slot,pointer) -> do
        (more,next) <- flattenPointer (route ++ [slot]) (Just pointer)
        merged <- combine values more
        pure (merged,addWorldCharge cost next)) (Map.empty,charge) (Map.toAscList pointers)
    comparePointer route (Just (WorldHamtLink old)) (Just (WorldHamtLink new)) = compareNodes route old new
    comparePointer route old new = do
      (before,beforeCharge) <- flattenPointer route old
      (after,afterCharge) <- flattenPointer route new
      let keys = Set.union (Map.keysSet before) (Map.keysSet after)
          changes = Map.fromSet (\key -> (Map.lookup key before,Map.lookup key after)) keys
      pure (Map.filter (uncurry (/=)) changes,subtractCharge afterCharge beforeCharge)
    compareNodes _ old new | old == new = pure (Map.empty,(0,0))
    compareNodes route old new = do
      (before,beforeCharge) <- readNode route old
      (after,afterCharge) <- readNode route new
      let slots = Set.union (Map.keysSet before) (Map.keysSet after)
      foldM (\(changes,cost) slot -> do
        (more,next) <- comparePointer (route ++ [slot]) (Map.lookup slot before) (Map.lookup slot after)
        merged <- combine changes more
        pure (merged,addWorldCharge cost next))
        (Map.empty,subtractCharge afterCharge beforeCharge) (Set.toAscList slots)
    subtractCharge (bytes,count) (oldBytes,oldCount) = (bytes-oldBytes,count-oldCount)

worldArray :: Int -> Decoder s ()
worldArray expected = decodeListLenCanonical >>= \count -> unless (count == expected) (fail "invalid compiler world tuple")

worldCID :: Decoder s BS.ByteString
worldCID = do
  tag <- decodeTagCanonical
  unless (tag == 42) (fail "invalid compiler world link tag")
  encoded <- decodeBytesCanonical
  unless (not (BS.null encoded) && BS.head encoded == 0 && supportedWorldCID (BS.tail encoded))
    (fail "unsupported compiler world child CID")
  pure (BS.copy (BS.tail encoded))

worldArrayDigest :: Decoder s BS.ByteString
worldArrayDigest = worldArray 32 >> BS.pack <$> replicateM 32 decodeWord8Canonical

decodeWorldModuleKey :: Decoder s (String,String)
decodeWorldModuleKey = do
  count <- decodeMapLenCanonical
  unless (count == 2) (fail "invalid compiler world module key")
  unitField <- decodeStringCanonical
  unit <- decodeStringCanonical
  moduleField <- decodeStringCanonical
  name <- decodeStringCanonical
  unless (unitField == "unit" && moduleField == "module")
    (fail "invalid compiler world module key fields")
  pure (T.unpack unit,T.unpack name)

encodeWorldModuleKey :: (String,String) -> E.Encoding
encodeWorldModuleKey (unit,name) = E.encodeMapLen 2
  <> E.encodeString "unit" <> E.encodeString (T.pack unit)
  <> E.encodeString "module" <> E.encodeString (T.pack name)

decodeWorldBinding :: Decoder s (BS.ByteString,BS.ByteString)
decodeWorldBinding = do
  count <- decodeMapLenCanonical
  unless (count == 2) (fail "invalid compiler world artifact binding")
  artifactField <- decodeStringCanonical
  artifact <- worldArrayDigest
  selectionField <- decodeStringCanonical
  selection <- worldArrayDigest
  unless (artifactField == "artifact" && selectionField == "selection")
    (fail "invalid compiler world artifact binding fields")
  pure (artifact,selection)

-- These are immutable logical facts under the existing world/input owner.
-- Artifact IDs, binding scopes and private Rust certification stay provenance;
-- only an exact selected association can identify an authenticated type row.
type WorldArtifactBinding = (BS.ByteString,BS.ByteString)

-- This typed projection is issued by Rust from one acquired compiler role.
-- Haskell authenticates its physical TYPE rows; it does not recheck the hidden
-- runtime native graph and cannot turn these bindings into execution grants.
data WorldPrimaryBinding
  = WorldInterfaceOnly WorldArtifactBinding
  | WorldOriginal WorldArtifactBinding WorldArtifactBinding !NativeCoverage

-- A selected association is provenance for an external symbol witness. It
-- grants no executable group permission; the held Rust input owner resolves it.
data WorldOriginalReference = WorldOriginalReference !T.Text !T.Text
  !WorldArtifactBinding !WorldArtifactBinding deriving (Eq,Ord,Show)

worldOriginalReferenceFor :: WorldInputFacts -> Module -> Maybe WorldOriginalReference
worldOriginalReferenceFor facts selected = fst <$> worldOriginalInputFor facts selected

worldOriginalInputFor :: WorldInputFacts -> Module -> Maybe (WorldOriginalReference,NativeCoverage)
worldOriginalInputFor facts selected = do
  let unit = unitString (moduleUnit selected)
      name = moduleNameString (moduleName selected)
  association <- Map.lookup (unit,name) (worldSelectedPrimary facts)
  case worldPrimaryBinding association of
    WorldOriginal interface original coverage ->
      Just (WorldOriginalReference (T.pack unit) (T.pack name) interface original,coverage)
    WorldInterfaceOnly _ -> Nothing

worldOriginalReferenceOwner :: WorldOriginalReference -> (T.Text,T.Text)
worldOriginalReferenceOwner (WorldOriginalReference unit name _ _) = (unit,name)

worldOriginalReferenceBindings :: WorldOriginalReference -> (WorldArtifactBinding,WorldArtifactBinding)
worldOriginalReferenceBindings (WorldOriginalReference _ _ interface original) = (interface,original)

data WorldPrimaryAssociation = WorldPrimaryAssociation
  { worldPrimaryBinding :: WorldPrimaryBinding
  , worldPrimaryRow :: ScopeInterfaceInput
  }

worldPrimaryInterfaceBinding :: WorldPrimaryAssociation -> WorldArtifactBinding
worldPrimaryInterfaceBinding association = case worldPrimaryBinding association of
  WorldInterfaceOnly interface -> interface
  WorldOriginal interface _ _ -> interface

data WorldPrimaryFacts = WorldPrimaryFacts
  { worldPrimarySelected :: Map.Map (String,String) WorldPrimaryAssociation
  , worldPrimaryRetainedCharge :: (Integer,Int)
  }

worldInputsPrimaryIsEmpty :: WorldInputFacts -> Bool
worldInputsPrimaryIsEmpty = Map.null . worldSelectedPrimary

readWorldLexicalSurface :: Map.Map BS.ByteString BS.ByteString -> BS.ByteString
  -> WorldPrimaryFacts -> IO WorldLexicalSurface
readWorldLexicalSurface frontier root primary = do
  body <- maybe (worldCorrupt "compiler world lexical surface is absent") pure (Map.lookup root frontier)
  (imports,selected,offeredProjections,installed,observation,unavailable) <- decodeWorldBytes (decodeSurface body) body
  declaration <- traverse (admitOffered False) selected
  observed <- traverse (admitOffered True) offeredProjections
  installedRows <- traverse admitInstalled installed
  let offered = maybe observed (: observed) declaration
      offeredOwners = Set.fromList [key | (key,_,_) <- maybe offeredProjections (: offeredProjections) selected]
      projections = observed ++ [row | ((key,_,_),row) <- zip installed installedRows, Set.notMember key offeredOwners]
      exports = concat [values | value <- offered, Just values <- [worldDeclarationExports value]]
      entries = 1 + toInteger (length projections) + toInteger (length imports) + toInteger (length exports)
        + toInteger (Set.size unavailable)
        + sum [toInteger (length (exportChildren value)) | value <- exports]
        + maybe 0 (\value -> 1 + toInteger (length (worldObservationImports value))) observation
  when (entries > toInteger (maxBound :: Int))
    (worldCorrupt "compiler world lexical retention count exceeds host range")
  pure WorldLexicalSurface
    { ownedLexicalImportLines = imports, ownedLexicalDeclaration = declaration
    , worldLexicalProjections = projections, ownedLexicalObservation = observation
    , ownedLexicalUnavailableValues = unavailable, worldLexicalCharge = (toInteger (BS.length body),fromInteger entries)
    }
  where
    admitOffered protected (owner,interface,encodedExports) = do
      association <- lookupAssociation owner
      unless (fst (worldPrimaryInterfaceBinding association) == interface)
        (worldCorrupt "world declaration facade has another selected interface artifact")
      exports <- either worldCorrupt pure (decodeDeclarationExports encodedExports)
      admitRow protected owner association (Just exports)
    admitInstalled (owner,artifact,selection) = do
      association <- lookupAssociation owner
      case worldPrimaryBinding association of
        WorldInterfaceOnly binding | binding == (artifact,selection) -> admitRow True owner association Nothing
        _ -> worldCorrupt "installed declaration facade differs from its selected interface-only binding"
    lookupAssociation owner = maybe (worldCorrupt "world declaration facade has no primary selected role") pure
      (Map.lookup owner (worldPrimarySelected primary))
    admitRow protected owner association exports = case worldPrimaryRow association of
        row@(ScopeInterfaceInput (artifact,_,_) evidence) -> do
          when (protected && evidence /= LexicalJoinEvidence)
            (worldCorrupt "protected declaration facade lacks its selected lexical Join")
          unless ((exactUnit artifact,exactModule artifact) == owner)
            (worldCorrupt "world declaration facade has another acquired interface owner")
          pure (WorldDeclarationSurface row exports)
    decodeSurface body = do
      count <- decodeListLenCanonical
      magic <- decodeStringCanonical
      unless ((count,magic) `elem` [(4,"TPCWLEX2"),(5,"TPCWLEX3"),(6,"TPCWLEX4"),(7,"TPCWLEX5")])
        (fail "unsupported compiler world lexical surface")
      imports <- importSpecs body
      unless (all completeImport imports) (fail "published compiler imports require complete import lines")
      selected <- optional (decodeDeclaration decodeBytesCanonical)
      observation <- optional $ do
        worldArray 4
        profile <- decodeWordCanonical >>= \case
          0 -> pure WorldWorkbenchObservation
          1 -> pure WorldHostCarrierObservation
          _ -> fail "unsupported world observation profile"
        fragment <- T.unpack <$> decodeStringCanonical
        when ('\0' `elem` fragment) (fail "invalid world observation source fragment")
        staticImports <- importSpecs body
        (request,input) <- optional (worldArray 2 >> ((,) <$> optional requestTypes <*> optional decodeCheckedSignature))
          >>= pure . maybe (Nothing,Nothing) id
        pure (WorldObservationScaffold profile fragment staticImports request input)
      offeredProjections <- if count == 4 then pure [] else do
        rows <- worldFactList (BS.length body) (decodeDeclaration decodeBytesCanonical)
        when (count == 5 && null rows) (fail "empty protected declaration projection")
        worldStrictlyOrdered "unordered or repeated protected declaration owners" [owner | (owner,_,_) <- rows]
        let protected = maybe [] worldObservationImports observation
        unless (all (\((_,name),_,_) -> name `elem` protected) rows)
          (fail "declaration facade lacks its protected source import")
        pure rows
      installed <- if count < 6 then pure [] else do
        rows <- worldFactList (BS.length body) (decodeDeclaration rawWorldDigestCanonical)
        when (count == 6 && null rows) (fail "empty installed declaration projection")
        worldStrictlyOrdered "unordered or repeated installed declaration owners" [owner | (owner,_,_) <- rows]
        let sourceImports = Set.fromList imports
        unless (all (\((_,name),_,_) -> Set.member ("import " ++ name) sourceImports) rows)
          (fail "installed declaration facade lacks its published source import")
        pure rows
      unavailable <- if count < 7 then pure [] else do
        names <- worldFactList (BS.length body) (T.unpack <$> worldBindingText)
        when (null names) (fail "empty unavailable World value selection")
        worldStrictlyOrdered "unordered or repeated unavailable World values" names
        pure names
      let encodeRows rows = E.encodeListLen (fromIntegral (length rows)) <> foldMap encodeDeclaration rows
          canonical = toStrictByteString (E.encodeListLen (fromIntegral count) <> E.encodeString magic
            <> encodeNames imports <> maybe E.encodeNull encodeDeclaration selected
            <> maybe E.encodeNull encodeObservation observation
            <> (if count == 4 then mempty else encodeRows offeredProjections)
            <> (if count < 6 then mempty else encodeRows installed)
            <> (if count < 7 then mempty else encodeNames unavailable))
      unless (canonical == body) (fail "world lexical surface must be canonical CBOR")
      pure (imports,selected,offeredProjections,installed,observation,Set.fromDistinctAscList unavailable)
    decodeDeclaration lastField = do
      worldArray 4
      unit <- T.unpack <$> worldBindingText
      name <- T.unpack <$> worldBindingText
      artifact <- rawWorldDigestCanonical
      value <- lastField
      pure ((unit,name),artifact,value)
    encodeDeclaration ((unit,name),artifact,value) = E.encodeListLen 4 <> E.encodeString (T.pack unit)
      <> E.encodeString (T.pack name) <> E.encodeBytes artifact <> E.encodeBytes value
    optional :: Decoder s value -> Decoder s (Maybe value)
    optional decoder = peekTokenType >>= \case
      TypeNull -> decodeNull >> pure Nothing
      _ -> Just <$> decoder
    importSpecs :: BS.ByteString -> Decoder s [String]
    importSpecs body = worldFactList (BS.length body) $ do
      spec <- T.unpack <$> worldBindingText
      when (any (`elem` ['\0','\n']) spec) (fail "invalid published compiler import specification")
      pure spec
    completeImport value = case splitAt 6 value of
      ("import",first:rest) -> isSpace first && any (not . isSpace) rest
      _ -> False
    requestTypes :: Decoder s (RequestHelperRecipe,RequestTypeSignatures)
    requestTypes = do
      worldArray 2
      recipe <- decodeStringCanonical >>= \case
        "none" -> pure NoRequestHelpers
        "actor-reply" -> pure ActorReplyHelpers
        _ -> fail "unsupported world observation request helper recipe"
      (,) recipe <$> decodeRequestTypeSignatures
    encodeNames imports = E.encodeListLen (fromIntegral (length imports))
      <> foldMap (E.encodeString . T.pack) imports
    encodeObservation (WorldObservationScaffold profile fragment imports request input) =
      E.encodeListLen 4 <> E.encodeWord (case profile of WorldWorkbenchObservation -> 0; WorldHostCarrierObservation -> 1)
        <> E.encodeString (T.pack fragment) <> encodeNames imports
        <> (if isNothing request && isNothing input then E.encodeNull else E.encodeListLen 2
          <> maybe E.encodeNull (\(recipe,types) -> E.encodeListLen 2
            <> E.encodeString (case recipe of NoRequestHelpers -> "none"; ActorReplyHelpers -> "actor-reply")
            <> encodeRequestTypeSignatures types) request
          <> maybe E.encodeNull encodeCheckedSignature input)

worldFactList :: Int -> Decoder s a -> Decoder s [a]
worldFactList bytes item = do
  count <- decodeListLenCanonical
  unless (count <= bytes) (fail "compiler world fact collection exceeds encoded body")
  replicateM count item

worldStrictlyOrdered :: Ord a => String -> [a] -> Decoder s ()
worldStrictlyOrdered label values = unless (and (zipWith (<) values (drop 1 values))) (fail label)

-- The acquisition association preserves the actual scoped bindings from the
-- admitted Rust role owner. Image equality cannot replace either binding.
decodeWorldPrimaryAssociation :: InterfaceOwner -> Int -> Decoder s (WorldPrimaryBinding,BS.ByteString)
decodeWorldPrimaryAssociation (unit,name) bytes = do
  worldArray 3
  magic <- decodeStringCanonical
  unless (magic == "TPCWPRIMARY3") (fail "unsupported compiler world primary product")
  count <- decodeListLenCanonical
  tag <- decodeWordCanonical
  selected <- case (tag,count) of
    (0,2) -> WorldInterfaceOnly <$> decodeWorldBinding
    (1,3) -> WorldOriginal <$> decodeWorldBinding <*> decodeWorldBinding <*> pure CompleteNative
    (2,4) -> do
      interface <- decodeWorldBinding
      original <- decodeWorldBinding
      groups <- worldFactList bytes $ do
        worldArray 2
        ordinal <- decodeWord32Canonical
        binders <- worldFactList bytes (worldArray 3 >> decodeWorldSymbol (T.pack unit) (T.pack name))
        pure (ordinal,binders)
      worldStrictlyOrdered "compiler world native coordinates are duplicate or unsorted" (map fst groups)
      WorldOriginal interface original <$> either fail pure (nativeFragments groups)
    _ -> fail "unsupported compiler world primary binding role"
  semantic <- decodeWorldSemanticRow bytes
  pure (selected,semantic)

-- In addition to each HAMT entry, keep a binding and an association.
-- Fragment carriers retain an ordinal index and a binder membership index.
worldPrimaryAssociationEntries :: WorldPrimaryBinding -> Int
worldPrimaryAssociationEntries (WorldOriginal _ _ (NativeFragments groups binders)) =
  2 + Map.size groups + Set.size binders
worldPrimaryAssociationEntries _ = 2

decodeWorldSemanticRow :: Int -> Decoder s BS.ByteString
decodeWorldSemanticRow bytes = do
  worldArray 6
  unit <- worldBindingText
  name <- worldBindingText
  producer <- rawWorldDigestCanonical
  image <- rawWorldDigestCanonical
  role <- decodeStringCanonical
  unless (role `elem` ["module","native-declaration","join","value"])
    (fail "unsupported compiler world semantic row role")
  required <- worldFactList bytes (worldArray 2 >> ((,) <$> worldBindingText <*> worldBindingText))
  worldStrictlyOrdered "compiler world row requirements are duplicate or unsorted" required
  pure (toStrictByteString (E.encodeListLen 6 <> E.encodeString unit <> E.encodeString name
    <> E.encodeBytes producer <> E.encodeBytes image <> E.encodeString role
    <> E.encodeListLen (fromIntegral (length required))
    <> foldMap (\(u,n) -> E.encodeListLen 2 <> E.encodeString u <> E.encodeString n) required))

rawWorldDigestCanonical :: Decoder s BS.ByteString
rawWorldDigestCanonical = do
  bytes <- decodeBytesCanonical
  unless (BS.length bytes == 32) (fail "invalid compiler world provenance digest")
  pure bytes

-- TPCWBIND4 names the occurrence root; raw CID bytes in visibility do not
-- become a Context DAG link by themselves. No legacy visibility is inferred.
decodeWorldBindingRoot :: Decoder s (Word64,BS.ByteString)
decodeWorldBindingRoot = do
  worldArray 3
  magic <- decodeStringCanonical
  unless (magic == "TPCWBIND4") (fail "unsupported compiler world bindings")
  scope <- decodeWord64Canonical
  root <- decodeBytesCanonical
  unless (supportedWorldCID root) (fail "unsupported compiler world binding root CID")
  pure (scope,root)

worldBindingText :: Decoder s T.Text
worldBindingText = do
  value <- decodeStringCanonical
  unless (not (T.null value) && not (T.any (== '\0') value))
    (fail "invalid compiler world binding identity")
  pure value

decodeWorldBindingValue :: Decoder s (SymbolIdentity,Word64,Word64,Word64,BS.ByteString)
decodeWorldBindingValue = decodeWorldBindingValueWith worldCID

decodeWorldBindingValueWith :: Decoder s BS.ByteString
  -> Decoder s (SymbolIdentity,Word64,Word64,Word64,BS.ByteString)
decodeWorldBindingValueWith rowCID = do
  token <- peekTokenType
  unless (token == TypeListLen) (fail "invalid compiler world binding value tuple")
  count <- decodeListLenCanonical
  unless (count == 5) (fail "invalid compiler world binding value tuple")
  worldArray 5
  unit <- worldBindingText
  name <- worldBindingText
  binder <- decodeWorldSymbol unit name
  variable <- decodeWord64Canonical
  scope <- decodeWord64Canonical
  generation <- decodeWord64Canonical
  row <- rowCID
  pure (binder,variable,scope,generation,row)

decodeWorldSymbol :: T.Text -> T.Text -> Decoder s SymbolIdentity
decodeWorldSymbol unit name = do
  namespace <- worldBindingText
  occurrence <- worldBindingText
  parentToken <- peekTokenType
  parent <- if parentToken == TypeNull then decodeNull >> pure Nothing else do
    value <- decodeStringCanonical
    when (T.any (== '\0') value) (fail "invalid compiler world record parent")
    pure (Just value)
  pure (SymbolIdentity unit name namespace occurrence parent)

-- Compare one exact canonical semantic row, including role/requirements, with
-- the existing receiving projection. A byte-image key alone omits those facts.
decodeWorldBindingRow :: Int -> Decoder s (BS.ByteString,WorldArtifactBinding,BS.ByteString,BS.ByteString,Map.Map WorldArtifactBinding BS.ByteString)
decodeWorldBindingRow payloadBytes = do
  worldArray 5
  semantic <- decodeWorldSemanticRow payloadBytes
  leaf <- decodeWorldBinding
  certified <- rawWorldDigestCanonical
  receipt <- rawWorldDigestCanonical
  dependencies <- worldFactList payloadBytes (worldArray 2 >> ((,) <$> decodeWorldBinding <*> decodeWorldSemanticRow payloadBytes))
  worldStrictlyOrdered "compiler world dependency manifest is duplicate or unsorted" (map fst dependencies)
  unless (fst leaf == certified) (fail "compiler world leaf differs from certified artifact")
  pure (semantic,leaf,certified,receipt,Map.fromDistinctAscList dependencies)

readWorldBindings :: Map.Map BS.ByteString BS.ByteString -> BS.ByteString -> BS.ByteString
  -> [(OfferedWorldRow,ScopeInterfaceInput)] -> IO (Map.Map String WorldBinding,(Integer,Int))
readWorldBindings frontier root producer visible = do
  (selected,(nodeBytes,nodeCount)) <- worldHamtMapWithCharge frontier root (T.unpack <$> worldBindingText) (E.encodeString . T.pack)
    decodeWorldBindingValue
  eligible <- forM [(offered,input) | (offered@((_,ParsedValueEvidence),_),input) <- visible] $ \(offered,input) -> do
    semantic <- toStrictByteString <$> worldSemanticRowEncoding producer offered
    pure (semantic,input)
  let rows = Map.fromList eligible
      referenced = Set.fromList [cid | (_,_,_,_,cid) <- Map.elems selected]
  -- Decode each shared row once; aliases retain that same immutable row value.
  decoded <- forM (Set.toAscList referenced) $ \cid -> do
    body <- maybe (worldCorrupt "compiler world binding row is absent") pure (Map.lookup cid frontier)
    (semantic,leaf,certified,receipt,manifest) <- decodeWorldBytes (decodeWorldBindingRow (BS.length body)) body
    input <- maybe (worldCorrupt "compiler world binding row differs from admitted visible value inputs") pure
      (Map.lookup semantic rows)
    checked <- case input of
      ScopeInterfaceInput row CheckedValueEvidence -> pure row
      _ -> worldCorrupt "compiler world binding row lost its checked value evidence"
    pure (cid,(WorldBindingRow checked semantic leaf manifest certified receipt cid,semantic,toInteger (BS.length body)))
  unless (length eligible == length visible && Map.keysSet rows == Set.fromList [semantic | (_,(_,semantic,_)) <- decoded])
    (worldCorrupt "compiler world visible input census differs from occurrence facts")
  let actual = Map.fromDistinctAscList decoded
      bytes = foldl' (\total (_,(_,_,size)) -> total + size) nodeBytes decoded
        + sum [64 * toInteger (Map.size (worldBindingDependencyManifest row)) | (_,(row,_,_)) <- decoded]
      -- The raw descriptor already charges these encoded bytes once. This
      -- additional conservative basis accounts for the decoded index without
      -- pretending to measure exact heap. Every alias owns a name record;
      -- only its distinct row record/backing is shared.
      entries = toInteger (Map.size selected) + toInteger nodeCount + toInteger (Set.size referenced)
        + sum [toInteger (Map.size (worldBindingDependencyManifest row)) | (_,(row,_,_)) <- decoded]
  when (entries > toInteger (maxBound :: Int))
    (worldCorrupt "compiler world binding retention count exceeds host range")
  bindings <- forM selected $ \(symbol,variable,scope,generation,cid) -> case Map.lookup cid actual of
    Just (row@(WorldBindingRow (artifact,_,_) _ _ _ _ _ _),_,_) -> do
      unless (parseSessionModule (exactModule artifact) == Just (SessionModule ValMod (Generation generation))
          && sessionModuleString (SessionModule ValMod (Generation generation)) == exactModule artifact)
        (worldCorrupt "compiler world binding generation differs from its checked value owner")
      pure (WorldBinding symbol variable scope generation row)
    _ -> worldCorrupt "compiler world binding has no decoded checked value row"
  -- Settle all charge work during acquisition, never at a hit or END.
  _ <- evaluate (bytes + entries + toInteger (Map.size bindings))
  pure (bindings,(bytes,fromInteger entries))

worldBindingIdentity :: WorldBinding -> (SymbolIdentity,Word64,Word64,Word64,BS.ByteString)
worldBindingIdentity binding = (worldBindingSymbol binding,worldBindingSessionVar binding
  ,worldBindingScope binding,worldBindingGeneration binding,worldBindingRowFactCID (worldBindingRow binding))

retainWorldBindingRows :: Map.Map BS.ByteString BS.ByteString -> BS.ByteString
  -> Map.Map InterfaceOwner WorldAdmittedRow -> Map.Map String WorldBinding
  -> IO (Map.Map BS.ByteString (WorldBindingRow,BS.ByteString,Integer,Int))
retainWorldBindingRows frontier _producer visible bindings = foldM retain Map.empty (Map.elems bindings)
  where
    retain indexed binding = do
      let row = worldBindingRow binding
          cid = worldBindingRowFactCID row
          (artifact,_,_) = worldBindingRowInterface row
      case Map.lookup cid indexed of
        Just (held,semantic,bytes,users) -> pure (Map.insert cid (held,semantic,bytes,users+1) indexed)
        Nothing -> do
          WorldAdmittedRow _ _ semantic _ _ <- maybe (worldCorrupt "world binding lost its visible row owner") pure
            (Map.lookup (exactUnit artifact,exactModule artifact) visible)
          body <- maybe (worldCorrupt "world binding row body is absent") pure (Map.lookup cid frontier)
          pure (Map.insert cid (row,semantic,worldBindingRetainedBytes row body,1) indexed)

readChangedWorldBinding :: Map.Map BS.ByteString BS.ByteString
  -> Map.Map BS.ByteString ScopeInterfaceInput
  -> (SymbolIdentity,Word64,Word64,Word64,BS.ByteString)
  -> IO (WorldBinding,BS.ByteString,Integer)
readChangedWorldBinding frontier eligible (symbol,variable,scope,generation,cid) = do
  body <- maybe (worldCorrupt "compiler world binding row is absent") pure (Map.lookup cid frontier)
  (semantic,leaf,certified,receipt,manifest) <- decodeWorldBytes (decodeWorldBindingRow (BS.length body)) body
  checked <- case Map.lookup semantic eligible of
    Just (ScopeInterfaceInput row CheckedValueEvidence) -> pure row
    _ -> worldCorrupt "compiler world binding row differs from admitted visible value inputs"
  let (artifact,_,_) = checked
  unless (parseSessionModule (exactModule artifact) == Just (SessionModule ValMod (Generation generation))
      && sessionModuleString (SessionModule ValMod (Generation generation)) == exactModule artifact)
    (worldCorrupt "compiler world binding generation differs from its checked value owner")
  pure (WorldBinding symbol variable scope generation (WorldBindingRow checked semantic leaf manifest certified receipt cid)
    ,semantic,worldBindingRetainedBytes (WorldBindingRow checked semantic leaf manifest certified receipt cid) body)

worldBindingRetainedBytes :: WorldBindingRow -> BS.ByteString -> Integer
worldBindingRetainedBytes row body = toInteger (BS.length body) + 64 * toInteger (Map.size (worldBindingDependencyManifest row))

addWorldCharge :: (Integer,Integer) -> (Integer,Integer) -> (Integer,Integer)
addWorldCharge (bytes,entries) (more,count) = (bytes+more,entries+count)

worldMapCharge :: Map.Map key value -> (Integer,Int) -> (Integer,Integer)
worldMapCharge values (bytes,nodes) = (bytes,toInteger nodes + toInteger (Map.size values))

-- This reader checks the complete projected product and admitted TYPE bytes.
-- Exact pair derivation is the trusted Rust issuer's responsibility, committed
-- alongside the opaque full runtime Context; hash equality is not authority.
readWorldPrimary :: Map.Map BS.ByteString BS.ByteString -> BS.ByteString -> BS.ByteString
  -> [(OfferedWorldRow,ScopeInterfaceInput)] -> IO WorldPrimaryFacts
readWorldPrimary frontier root producer base = do
  (links,hamtCharge) <- worldHamtMapWithCharge frontier root decodeWorldModuleKey encodeWorldModuleKey worldCID
  eligible <- forM base $ \(offered,input@(ScopeInterfaceInput row _)) -> do
    semantic <- toStrictByteString <$> worldSemanticRowEncoding producer offered
    pure (rowOwner row,(semantic,input))
  let rows = Map.fromList eligible
  unless (Map.size rows == length eligible && Map.keysSet links == Map.keysSet rows)
    (worldCorrupt "compiler world primary census differs from admitted base inputs")
  selected <- forM (Map.toAscList links) $ \(owner,cid) -> do
    body <- maybe (worldCorrupt "compiler world primary product is absent") pure (Map.lookup cid frontier)
    (binding,semantic) <- decodeWorldBytes (decodeWorldPrimaryAssociation owner (BS.length body)) body
    case Map.lookup owner rows of
      Just (expected,input) | semantic == expected ->
        pure (owner,(WorldPrimaryAssociation binding input,toInteger (BS.length body)))
      _ -> worldCorrupt "compiler world primary product differs from admitted owner or TYPE facts"
  let facts = Map.fromDistinctAscList [(owner,association) | (owner,(association,_)) <- selected]
      (bytes,entries) = addWorldCharge (worldMapCharge links hamtCharge)
        (sum [size | (_,(_,size)) <- selected]
        ,sum (map (toInteger . worldPrimaryAssociationEntries . worldPrimaryBinding) (Map.elems facts)))
  when (entries > toInteger (maxBound :: Int)) (worldCorrupt "compiler world primary retention count exceeds host range")
  pure (WorldPrimaryFacts facts (bytes,fromInteger entries))

-- A held predecessor already established the complete primary/base census.
-- Check the union of semantic and transport edits: an unchanged association
-- must not borrow a replacement base row merely because its owner still exists.
advanceWorldPrimary :: Map.Map BS.ByteString BS.ByteString -> BS.ByteString -> BS.ByteString
  -> WorldPrimaryFacts -> Map.Map InterfaceOwner WorldAdmittedRow
  -> [WorldAdmittedRow] -> [WorldAdmittedRow] -> IO WorldPrimaryFacts
advanceWorldPrimary frontier oldRoot newRoot previous base removed added = do
  (changes,nodeCharge) <- worldHamtChanges frontier oldRoot newRoot
    decodeWorldModuleKey encodeWorldModuleKey worldCID
  let changedRows = Set.fromList [rowOwner input | WorldAdmittedRow _ (ScopeInterfaceInput input _) _ _ _ <- removed ++ added]
      touched = Set.union (Map.keysSet changes) changedRows
  initialCharge <- checkedWorldCharge (worldPrimaryRetainedCharge previous) nodeCharge
  (selected,charge) <- foldM (advance changes) (worldPrimarySelected previous,initialCharge) (Set.toAscList touched)
  timing <- readTimingEnabled
  emitCount timing "world.successor.primary_changed_associations" (toInteger (Map.size changes))
  emitCount timing "world.successor.primary_validation_rows" (toInteger (Set.size touched))
  pure (WorldPrimaryFacts selected charge)
  where
    body cid = maybe (worldCorrupt "compiler world primary product is absent") pure (Map.lookup cid frontier)
    advance changes (selected,charge) key = case Map.lookup key changes of
      Nothing -> worldCorrupt "world primary transport changed without its semantic association"
      Just (before,after) -> do
        unless (isJust after == Map.member key base)
          (worldCorrupt "compiler world primary census differs from admitted base inputs")
        released <- case (before,Map.lookup key selected) of
          (Nothing,Nothing) -> pure charge
          (Just cid,Just old) -> do
            oldBody <- body cid
            checkedWorldCharge charge (-toInteger (BS.length oldBody),-1 - worldPrimaryAssociationEntries (worldPrimaryBinding old))
          _ -> worldCorrupt "compiler world primary delta differs from its predecessor"
        case after of
          Nothing -> pure (Map.delete key selected,released)
          Just cid -> do
            nextBody <- body cid
            (binding,semantic) <- decodeWorldBytes (decodeWorldPrimaryAssociation key (BS.length nextBody)) nextBody
            input <- case Map.lookup key base of
              Just (WorldAdmittedRow _ row expected _ _) | semantic == expected -> pure row
              _ -> worldCorrupt "compiler world primary product differs from admitted owner or TYPE facts"
            nextCharge <- checkedWorldCharge released (toInteger (BS.length nextBody),1 + worldPrimaryAssociationEntries binding)
            pure (Map.insert key (WorldPrimaryAssociation binding input) selected,nextCharge)

-- Scan the fixed DAG-CBOR block envelope for CID links before schema-specific
-- decoding. Counting pending values avoids an unbounded recursive term tree;
-- every pending value needs at least one byte of the already bounded body.
worldBlockLinks :: Int -> Decoder s (Set.Set BS.ByteString)
worldBlockLinks bytes = scan 1 bytes Set.empty
  where
    scan 0 _ links = pure links
    scan pending budget links = do
      unless (budget > 0 && pending <= toInteger budget) (fail "world block exceeds its encoded structure bound")
      token <- peekTokenType
      let scalar action = action >> scan (pending-1) (budget-1) links
          container multiplier decoder = do
            count <- decoder
            let next = pending-1 + multiplier * toInteger count
            unless (next <= toInteger (budget-1)) (fail "world block container exceeds its encoded body")
            scan next (budget-1) links
      case token of
        TypeUInt -> scalar (void decodeIntegerCanonical)
        TypeUInt64 -> scalar (void decodeIntegerCanonical)
        TypeNInt -> scalar (void decodeIntegerCanonical)
        TypeNInt64 -> scalar (void decodeIntegerCanonical)
        TypeBytes -> scalar (void decodeBytesCanonical)
        TypeString -> scalar (void decodeStringCanonical)
        TypeBool -> scalar (void decodeBool)
        TypeNull -> scalar decodeNull
        TypeFloat64 -> do
          value <- decodeDouble
          when (isNaN value || isInfinite value) (fail "world block has a nonfinite number")
          scan (pending-1) (budget-1) links
        TypeListLen -> container 1 decodeListLenCanonical
        TypeListLen64 -> container 1 decodeListLenCanonical
        TypeMapLen -> container 2 decodeMapLenCanonical
        TypeMapLen64 -> container 2 decodeMapLenCanonical
        TypeTag -> do
          tag <- decodeTagCanonical
          unless (tag == 42) (fail "unsupported world block tag")
          encoded <- decodeBytesCanonical
          unless (not (BS.null encoded) && BS.head encoded == 0 && supportedWorldCID (BS.tail encoded))
            (fail "unsupported world block child CID")
          let next = Set.insert (BS.tail encoded) links
          Set.size next `seq` scan (pending-1) (budget-1) next
        _ -> fail "unsupported world block encoding"

-- A cold transfer row is matched against the exact root-bound semantic fact.
-- Physical paths and arena aliases never replace logical association identity.
worldSemanticRowEncoding :: BS.ByteString -> OfferedWorldRow -> IO E.Encoding
worldSemanticRowEncoding producer ((row@(iface,_,_),evidence),image) = do
  role <- case evidence of
    ParsedModuleEvidence descriptor -> case descriptorPurpose descriptor of
      ScopeInterface SourceOriginalRole -> pure "module"
      ScopeInterface NativeDeclarationRole -> pure "native-declaration"
      CandidateCarrier -> worldCorrupt "world row has no semantic scope role"
    ParsedJoinEvidence -> pure "join"
    ParsedValueEvidence -> pure "value"
  let (unit,name) = rowOwner row
      required = Set.toAscList (Set.fromList (exactRequirements iface))
  pure (E.encodeListLen 6 <> text unit <> text name <> E.encodeBytes producer <> E.encodeBytes image
    <> text role <> E.encodeListLen (fromIntegral (length required))
    <> foldMap (\(ownerUnit,ownerName) -> E.encodeListLen 2 <> text ownerUnit <> text ownerName) required)
  where text = E.encodeString . T.pack

selectWorldRowParts :: BS.ByteString -> [OriginalInputImage] -> OfferedWorldRow -> IO [OriginalInputReference]
selectWorldRowParts producer images ((row@(iface,packages,packageSha),evidence),expectedImage) = case matching of
  [OriginalInputImage _ _ _ parts] -> pure
    [reference | (kind,reference) <- parts
      , (kind,originalInputPath reference,originalInputSha256 reference) `elem` expected]
  _ -> worldCorrupt "world interface row lacks one exact owned input image"
  where
    expected = [(InputInterface,exactPath iface,exactSha256 iface),(InputPackages,packages,packageSha)]
      ++ case evidence of
        ParsedModuleEvidence descriptor ->
          [(InputCertificate,descriptorCertificatePath descriptor,descriptorCertificateSha256 descriptor)]
            ++ [(InputCore,canonicalCorePath core,canonicalCoreSha256 core) | core <- maybe [] pure (descriptorCore descriptor)]
        _ -> []
    matching = [image | image@(OriginalInputImage issuer key seal parts) <- images
      , issuer == hexBytes producer, key == rowOwner row, seal == hexBytes expectedImage
      , all (`elem` [(kind,originalInputPath reference,originalInputSha256 reference) | (kind,reference) <- parts]) expected]

decodeWorldInputs :: Int -> Decoder s OfferedWorldInputs
decodeWorldInputs payloadBytes = do
  array 11
  magic <- string
  version <- decodeWord
  unless (magic == "TPCWORLD" && version == 6) (fail "unsupported compiler world descriptor")
  restoration <- decodeBytes
  source <- absolute
  producer <- rawWorldDigest
  profile <- rawWorldDigest
  array 3
  base <- worldRows
  visible <- worldRows
  dependencies <- decodeWorldDependencyRows payloadBytes
  acquisition <- decodeInputAcquisition
  visibility <- decodeBytes
  primary <- decodeBytes
  blocks <- bounded payloadBytes (array 2 >> ((,) <$> decodeBytes <*> decodeBytes))
  unless (not (BS.null primary) && any ((== primary) . fst) blocks)
    (fail "primary context root block is absent")
  pure (OfferedWorldInputs restoration source producer profile base visible dependencies acquisition visibility primary blocks)
  where worldRows = bounded payloadBytes (array 2 >> ((,) <$> decodeInterfaceRow <*> rawWorldDigest))

decodeWorldRestoration :: Decoder s WorldRestoration
decodeWorldRestoration = do
  worldArray 10
  magic <- decodeStringCanonical
  version <- decodeWordCanonical
  unless (magic == "TPCWREST" && version == 6) (fail "unsupported compiler world restoration")
  WorldRestoration <$> worldRawCID <*> rawWorldDigestCanonical <*> rawWorldDigestCanonical <*> rawWorldDigestCanonical
    <*> decodeWord64Canonical <*> worldRawCID <*> worldRawCID <*> worldRawCID

worldRawCID :: Decoder s BS.ByteString
worldRawCID = do
  cid <- decodeBytesCanonical
  unless (supportedWorldCID cid) (fail "unsupported compiler world root CID")
  pure (BS.copy cid)

rawWorldDigest :: Decoder s BS.ByteString
rawWorldDigest = decodeBytes >>= \bytes -> if BS.length bytes == 32 then pure (BS.copy bytes) else fail "invalid world digest"

hexBytes :: BS.ByteString -> String
hexBytes = concatMap (\byte -> let value = showHex byte "" in replicate (2-length value) '0' ++ value) . BS.unpack

type WorldSourceParser = StateT BS.ByteString (Either String)

decodeWorldSources :: BS.ByteString -> Either String CapturedWorldSources
decodeWorldSources bytes = do
  ((origin,roots),remaining) <- runStateT parse bytes
  unless (BS.null remaining) (Left "source domain has trailing bytes")
  pure (CapturedWorldSources origin (SHA.hash bytes) roots)
  where
    parse = do
      magic <- worldTake 8
      unless (magic == "TPCSRC01") (lift (Left "unsupported captured source domain"))
      origin <- worldFrame
      roots <- worldCounted 4 $ do
        files <- worldCounted 8 $ do
          pathBytes <- worldFrame
          path <- either (const (lift (Left "source path is not UTF-8"))) (pure . T.unpack) (TE.decodeUtf8' pathBytes)
          body <- worldFrame
          pure (path,body)
        unless (and (zipWith (<) (map fst files) (drop 1 (map fst files))))
          (lift (Left "captured source paths are not strictly sorted"))
        let ordered = Map.fromDistinctAscList files
        lift (validateSourceFiles ordered)
        pure (WorldSourceRoot ordered)
      pure (origin,roots)

worldTake :: Int -> WorldSourceParser BS.ByteString
worldTake count = do
  remaining <- get
  if count < 0 || count > BS.length remaining then lift (Left "truncated captured source domain")
    else do
      let (value,rest) = BS.splitAt count remaining
      put rest
      pure value

worldWord :: WorldSourceParser Int
worldWord = do
  bytes <- worldTake 4
  let value = sum [toInteger byte `shiftL` (8 * position) | (position,byte) <- zip [0..] (BS.unpack bytes)]
  if value > toInteger (maxBound :: Int) then lift (Left "source frame exceeds host range") else pure (fromInteger value)

worldFrame :: WorldSourceParser BS.ByteString
worldFrame = worldWord >>= worldTake

worldCounted :: Int -> WorldSourceParser a -> WorldSourceParser [a]
worldCounted minimumBytes item = do
  count <- worldWord
  remaining <- get
  when (count > BS.length remaining `div` minimumBytes) (lift (Left "source count exceeds remaining input"))
  replicateM count item

decodeNativeArtifact :: Decoder s NativeArtifact
decodeNativeArtifact = do
  artifact <- decodeBytes
  unless (BS.length artifact == 32) (fail "invalid Original artifact identity")
  pure (NativeArtifact artifact)

decodeNativeOriginalResolution :: Decoder s NativeOriginalResolution
decodeNativeOriginalResolution = do
  array 13
  sourceUnit <- nonempty
  sourceModule <- nonempty
  sourceVersion <- canonicalDigest
  sourceOrdinal <- ordinal
  globalIndex <- ordinal
  targetUnit <- nonempty
  targetModule <- nonempty
  interface <- binding
  original <- binding
  binder <- identity
  targetVersion <- canonicalDigest
  targetOrdinal <- ordinal
  artifact <- decodeNativeArtifact
  pure (NativeOriginalResolution
    (artifact,sourceUnit,sourceModule,sourceVersion,sourceOrdinal,globalIndex)
    (Native.NativeOriginalBindingImport targetUnit targetModule interface original)
    binder (targetUnit,targetModule,targetVersion,targetOrdinal))
  where
    ordinal = do
      value <- decodeWord
      unless (value <= 4294967295) (fail "native Original resolution index exceeds u32")
      pure value
    binding = array 2 >> ((,) <$> bindingDigest <*> bindingDigest)
    bindingDigest = do
      value <- decodeBytes
      unless (BS.length value == 32) (fail "native Original resolution binding digest width")
      pure value

decodeScope :: Decoder s (OfferedScope, [(String, FilePath)], [((String,String),ParsedInterfaceEvidence)],
  [OfferedNativeProduct],InputAcquisition,[NativeOriginalResolution],[OfferedHistoricalGroups])
decodeScope = do
  count <- decodeListLen
  magic <- string
  version <- string
  unless (magic == "TPEXACTSCOPE" && version == "19" && count == 13)
    (fail "unsupported exact scope")
  semantic <- digestField
  producer <- digestField
  interfaceRows <- decodeInterfaceRows
  let interfaces = map fst interfaceRows
      interfaceEvidence = [((exactUnit iface,exactModule iface),evidence)
        | ((iface,_,_),evidence) <- interfaceRows]
      canonicalOwners = [key | (key,ParsedModuleEvidence _) <- interfaceEvidence]
  lexical <- bounded 4096 $ do
    array 2
    node <- owner
    imports <- bounded 4096 owner
    unique "exact lexical imports" imports
    pure (node, imports)
  nativeProducts <- bounded 4096 $ do
    array 11
    originalProduct <- ExactProduct <$> nonempty <*> nonempty <*> digestField
      <*> digestField <*> digestField <*> absolute <*> pure []
    selected <- nativeOrdinals "selected"
    descriptor <- array 2 >> (,) <$> absolute <*> canonicalDigest
    availabilityCount <- decodeListLen
    availabilityTag <- nonempty
    availability <- case (availabilityTag,availabilityCount) of
      ("full-carrier",1) -> pure OfferedFullCarrier
      ("issued-groups",2) -> OfferedIssuedGroups <$> nativeOrdinals "available"
      _ -> fail "invalid exact native availability"
    classification <- nonempty >>= \case
      "compiler-original" -> pure CompilerOriginalInput
      "private-native" -> pure PrivateNativeInput
      _ -> fail "invalid exact native input classification"
    OfferedNativeProduct originalProduct selected descriptor availability classification <$> decodeNativeArtifact
  let products = [product | OfferedNativeProduct product _ _ _ _ _ <- nativeProducts]
      keys = [(exactUnit iface, exactModule iface) | (iface, _, _) <- interfaces]
      selected = map fst lexical
      productKeys = [(originalUnit originalProduct, originalModule originalProduct) | originalProduct <- products]
  unique "exact interface owners" keys
  unique "exact module names" (map snd keys)
  unique "exact lexical owners" selected
  unique "exact product owners" productKeys
  unique "exact Original artifacts" [artifact | OfferedNativeProduct _ _ _ _ _ artifact <- nativeProducts]
  unless (all (`elem` keys) selected
      && all (`elem` selected) (concatMap snd lexical)
      && all (`elem` keys) productKeys
      && all (`elem` canonicalOwners) productKeys
      && all (\(iface, _, _) -> all (`elem` keys) (exactRequirements iface)) interfaces
      && all (\originalProduct -> any (\(iface, _, _) ->
          (exactUnit iface, exactModule iface) == (originalUnit originalProduct, originalModule originalProduct)
          && exactSha256 iface == originalIfaceSha256 originalProduct) interfaces) products)
    (fail "incomplete or conflicting exact owner closure")
  executionToken <- peekTokenType
  (descriptors, executionOwners) <- if executionToken /= TypeNull then do
    array 2
    graphs <- decodeExecutionSourceDescriptors
    references <- decodeExecutionSourceReferences
    pure (graphs, references)
    else decodeNull >> pure ([], [])
  nullPurpose <- (== TypeNull) <$> peekTokenType
  (requestTypes, checkedPurpose) <- if nullPurpose
    then do
      decodeNull
      pure (Nothing, NoCheckedPurpose)
    else do
    outerCount <- decodeListLen
    outerPurpose <- string
    (requestTypes, purpose) <- if outerPurpose == "request-types2" then do
      unless (outerCount == 4) (fail "invalid native request type admission")
      native <- decodeRequestTypeSignatures
      recipe <- string >>= \tag -> case tag of
        "none" -> pure NoRequestHelpers
        "actor-reply" -> pure ActorReplyHelpers
        _ -> fail "unsupported request helper recipe"
      token <- peekTokenType
      inner <- if token == TypeNull then decodeNull >> pure Nothing
        else Just <$> ((,) <$> decodeListLen <*> string)
      pure (Just (recipe, native), inner)
      else pure (Nothing, Just (outerCount, outerPurpose))
    admission <- maybe (pure NoCheckedPurpose)
      (uncurry decodePurpose) purpose
    pure (requestTypes, admission)
  published <- bounded 4096 $ do
    array 8
    root <- (,) <$> nonempty <*> nonempty
    interfaceSha <- digestField
    productSha <- digestField
    _revision <- nonempty
    _inputIdentity <- nonempty
    _selectionSha <- digestField
    unless (root `elem` selected && any (\originalProduct ->
      (originalUnit originalProduct,originalModule originalProduct) == root
        && originalIfaceSha256 originalProduct == interfaceSha
        && originalProductSha256 originalProduct == productSha) products)
      (fail "published source selection differs from exact original custody")
    dependencies <- bounded 4096 $ do
      array 4
      owner <- (,) <$> nonempty <*> nonempty
      interface <- digestField
      product <- digestField
      unless (owner /= root && owner `elem` selected && any (\original ->
        (originalUnit original,originalModule original) == owner
          && originalIfaceSha256 original == interface
          && originalProductSha256 original == product) products)
        (fail "completed source dependency differs from selected original custody")
      pure owner
    unique "completed source dependencies" dependencies
    pure (root,dependencies)
  unique "published source roots" (map fst published)
  acquisition <- decodeInputAcquisition
  resolutions <- bounded 65536 decodeNativeOriginalResolution
  historical <- bounded 4096 $ do
    array 8
    carrier <- (,,,,) <$> nonempty <*> nonempty <*> canonicalDigest <*> canonicalDigest <*> canonicalDigest
    certificate <- array 2 >> (,) <$> absolute <*> canonicalDigest
    selected@(NativeOrdinalSelection ordinals) <- nativeOrdinals "historical"
    when (null ordinals) (fail "empty historical native group selection")
    artifact <- decodeNativeArtifact
    pure (carrier,certificate,selected,artifact)
  unique "historical Original artifacts" [artifact | (_,_,_,artifact) <- historical]
  pure (OfferedScope producer semantic interfaces lexical products executionOwners
    checkedPurpose requestTypes published, descriptors, interfaceEvidence, nativeProducts,acquisition,resolutions,historical)
  where
    nativeOrdinals role = do
      ordinals <- bounded 65536 decodeWord
      unless (all (<= 4294967295) ordinals) (fail ("exact native " ++ role ++ " ordinal exceeds u32"))
      unique ("exact native " ++ role ++ " ordinals") ordinals
      pure (NativeOrdinalSelection ordinals)
    decodePurpose authCount purpose = case purpose of
      "host-activation-renderer2" -> do
        unless (authCount == 10) (fail "invalid activation renderer admission")
        originalDigest <- digestField
        budget <- decodeWord64
        templateSha <- digestField
        native <- decodeCheckedSignature
        witness <- decodeBytes
        unless (not (BS.null witness) && BS.length witness <= 4 * 1024 * 1024)
          (fail "activation input witness exceeds bound")
        either fail pure (validateCheckedTypeWitnessBytes witness)
        unless (budget <= fromIntegral (maxBound :: Int)
            && originalDigest /= replicate 64 '0' && signatureKey native == "activation-input")
          (fail "invalid activation renderer input identity")
        originalInputs <- templateInterfaces
        unless (all ((== "main") . templateInterfaceUnit) originalInputs)
          (fail "activation renderer original graph belongs to another home unit")
        originalTarget <- decodeListLen >>= \case
          2 -> InterfacePreviewTarget <$> ((,) <$> nonempty <*> nonempty)
          6 -> do
            magic <- string
            unless (magic == "TPCWPRIVATE1") (fail "unsupported activation preview private target")
            PrivatePreviewTarget <$> owner <*> decodeBytes <*> bounded 4096 owner
              <*> bounded 65536 owner <*> bounded 65536 owner
          _ -> fail "invalid activation preview original target"
        either fail pure (validateActivationPreviewTarget originalInputs originalTarget)
        origin <- peekTokenType >>= \case
          TypeNull -> decodeNull >> case originalTarget of
            InterfacePreviewTarget target -> pure (IndependentPreview target)
            PrivatePreviewTarget{} -> fail "private activation preview lacks its World source domain"
          _ -> WorldPreview <$> rawWorldDigest <*> pure originalTarget
        paths <- includePaths
        pure (ExactActivationPreviewPurpose (ActivationPreviewAdmission originalDigest budget
          templateSha native witness originalInputs origin) paths)
      "inspection1" -> do
        unless (authCount == 4) (fail "invalid inspection admission")
        injected <- bounded 4096 nonempty
        values <- valueInterfaces
        unique "inspection injected modules" injected
        validateInterfaces injected values
        paths <- includePaths
        pure (ExactInspectionPurpose values paths)
      "reload-inspection1" -> do
        unless (authCount == 4) (fail "invalid reload inspection admission")
        injected <- bounded 4096 nonempty
        values <- valueInterfaces
        unique "reload inspection injected modules" injected
        validateInterfaces injected values
        paths <- includePaths
        pure (ExactReloadInspectionPurpose values paths)
      _ -> fail "unsupported exact compile purpose"
    nullable decoder = do
      token <- peekTokenType
      if token == TypeNull then decodeNull >> pure Nothing else Just <$> decoder
    includePaths = bounded 4096 $ do
      path <- absolute
      when (T.length (T.pack path) > 65536) (fail "checked search path exceeds bound")
      pure path
    valueInterfaces = bounded 4096 $ do
      array 4
      ExactIfaceArtifact <$> nonempty <*> nonempty <*> absolute <*> digestField <*> pure []
    validateInterfaces injected values = do
      unique "checked value interface owners" (map exactModule values)
      unless (all checkedValueOwner values
          && length values == length injected && all (`elem` injected) (map exactModule values))
        (fail "checked value bytes differ from injected owner inventory")
    templateInterfaces = do
      inputs <- bounded 4096 (array 4 >> CheckedTemplateInterface <$> nonempty <*> nonempty <*> digestField
        <*> bounded 4096 (array 2 >> (,) <$> nonempty <*> nonempty))
      let owners = [(templateInterfaceUnit input,templateInterfaceModule input) | input <- inputs]
          ownerSet = Set.fromList owners
      unique "checked template interfaces" owners
      unless (sum (map (length . templateInterfaceImports) inputs) <= 65536)
        (fail "checked template graph exceeds its edge bound")
      forM_ inputs $ \input -> do
        unique "checked template edges" (templateInterfaceImports input)
        unless (all (`Set.member` ownerSet) (templateInterfaceImports input))
          (fail "checked template edge leaves its captured graph")
      pure inputs

identity :: Decoder s SymbolIdentity
identity = do
  array 5
  unit <- decodeString
  name <- decodeString
  namespace <- decodeString
  occurrence <- decodeString
  token <- peekTokenType
  parent <- if token == TypeNull then decodeNull >> pure Nothing else Just <$> decodeString
  pure (SymbolIdentity unit name namespace occurrence parent)

owner :: Decoder s (String, String)
owner = array 2 >> (,) <$> nonempty <*> nonempty

array :: Int -> Decoder s ()
array count = decodeListLen >>= \actual -> unless (actual == count) (fail "invalid exact scope row")

bounded :: Int -> Decoder s a -> Decoder s [a]
bounded limit item = do
  count <- decodeListLen
  when (count > limit) (fail "exact scope inventory exceeds bound")
  replicateM count item

unique :: Ord a => String -> [a] -> Decoder s ()
unique label values = unless (Set.size (Set.fromList values) == length values) (fail ("duplicate " ++ label))

string :: Decoder s String
string = T.unpack <$> decodeString

nonempty :: Decoder s String
nonempty = do
  value <- string
  unless (not (null value)) (fail "empty exact owner")
  pure value

absolute :: Decoder s FilePath
absolute = do
  value <- string
  unless (isAbsolute value) (fail "relative exact artifact path")
  pure value

digestField :: Decoder s String
digestField = do
  value <- string
  unless (length value == 64 && all isHexDigit value) (fail "invalid exact digest")
  pure value

digest :: BS.ByteString -> String
digest = concatMap (\byte -> let value = showHex byte "" in replicate (2 - length value) '0' ++ value)
  . BS.unpack . SHA.hash
