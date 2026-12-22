{-# LANGUAGE BangPatterns #-}

-- | GHC-owned immutable type evidence and constructor ID issuance.
module Tidepool.ConstructorIdentity
  ( IdentityResolver, captureIdentityResolver, unionIdentityResolvers
  , TypeIdentityFailure(..), resolveTypeIdentity
  , ResolvedTypeIdentity, resolveTypeIdentityEvidence, resolvedTypeIdentity
  , IssuedConstructor, issuedDataCon, issuedConstructorIdentity, issuedConstructorHostId
  , issuedIdentityResolver, issueConstructor, issueConstructorWithFamily, wiredInConstructor
  , ResolverCensus(..), censusIssuedResolvers
  ) where

import Control.Exception (Exception)
import Control.Monad (foldM, when)
import Data.IntMap.Strict qualified as IntMap
import Data.Set qualified as Set
import Data.Bits ((.|.), shiftL)
import Data.ByteString qualified as BS
import Data.Maybe (mapMaybe)
import Data.Text (Text)
import Data.Word (Word64)
import Codec.CBOR.Write (toStrictByteString)
import Crypto.Hash.SHA256 qualified as SHA256
import GHC.Core.TyCon (TyCon, tyConName, isPromotedDataCon_maybe)
import GHC.Core.DataCon (DataCon, dataConName, dataConTyCon, dataConWorkId)
import GHC.Driver.Env (HscEnv, hsc_HPT, hscEPS)
import GHC.Types.Name (nameModule_maybe, nameOccName, isWiredInName)
import GHC.Types.Name.Occurrence (isDataOcc, mkTcOcc)
import GHC.Unit.Home.ModInfo (eltsHpt, hm_iface)
import GHC.Unit.External (ExternalPackageState(eps_PIT))
import GHC.Unit.Module.Env (ModuleEnv, extendModuleEnvList, lookupModuleEnv, moduleEnvKeys)
import GHC.Unit.Module.ModIface (ModIface, mi_module, mi_final_exts, mi_hash_fn, mi_iface_hash)
import GHC.Unit.Module (moduleNameString)
import GHC.Unit.Types (Module, moduleName)
import GHC.Utils.Fingerprint (Fingerprint(..))
import System.Environment (lookupEnv)
import Tidepool.Logging (compilerDiagnostic)
import System.Mem.StableName (StableName, makeStableName, hashStableName)
import Tidepool.Timing (readTimingEnabled, emitCount)
import Tidepool.Identity (nameSymbolIdentity, qualifiedName, varId)
import Tidepool.ExecutionSchema (SymbolIdentity(..), TypeIdentity(..), TypeVersion(..), ConstructorIdentity(..))
import Tidepool.ExecutionEncode (encodeConstructorIdentity)

-- Each snapshot shares GHC's immutable package index with the selected
-- HOME and defining interfaces overlaid on it. A union looks up only the
-- requested owner in each snapshot and preserves the order of alternatives.
newtype IdentityResolver = IdentityResolver [ModuleEnv ModIface]

ownerInterfaces :: Module -> IdentityResolver -> [ModIface]
ownerInterfaces owner (IdentityResolver snapshots) =
  mapMaybe (\snapshot -> lookupModuleEnv snapshot owner) snapshots

captureIdentityResolver :: HscEnv -> Maybe ModIface -> IO IdentityResolver
captureIdentityResolver env defining = do
  timing <- readTimingEnabled
  emitCount timing "identity_resolver_capture" 1
  external <- hscEPS env
  let home = [(mi_module iface,iface) | info <- eltsHpt (hsc_HPT env), let iface = hm_iface info]
      explicit = [(mi_module iface,iface) | iface <- maybe [] pure defining]
  trace <- lookupEnv "TIDEPOOL_MEMO_TRACE"
  when (trace == Just "1") $ mapM_ (\(owner, iface) ->
    when (moduleNameString (moduleName owner) == "Tidepool.Effects.Core") $
      compilerDiagnostic $ "nominal-interface-custody defining="
        ++ show (moduleNameString . moduleName . mi_module <$> defining)
        ++ " owner=" ++ moduleNameString (moduleName owner)
        ++ " iface=" ++ show (mi_iface_hash (mi_final_exts iface))
        ++ " declarations=" ++ show
          [(name, snd <$> mi_hash_fn (mi_final_exts iface) (mkTcOcc name))
          | name <- ["Worktree", "WorktreeSpec", "WorktreeError", "WorkspaceHandle",
              "WorktreeHandle", "WorktreeId", "WorktreeSummary", "SubmissionObservation",
              "BranchName", "GitOid", "MergeRequest", "MergeOutcome"]]) home
  -- Force the completed overlay even for a dormant resolver. Leaving this
  -- projection lazy captures the task's HscEnv, including its mutable state.
  let !selected = extendModuleEnvList (eps_PIT external) (home ++ explicit)
  pure (IdentityResolver [selected])

unionIdentityResolvers :: [IdentityResolver] -> IdentityResolver
unionIdentityResolvers resolvers = IdentityResolver (concat [rows | IdentityResolver rows <- resolvers])

data TypeIdentityFailure
  = MissingTypeOwner Text
  | MissingTypeInterface SymbolIdentity
  | MissingTypeDeclarationHash SymbolIdentity
  | AmbiguousTypeDeclarationHash SymbolIdentity [TypeVersion]
  | ConstructorParentOwnerMismatch SymbolIdentity SymbolIdentity
  | ConstructorParentIdentityMismatch TypeIdentity TypeIdentity
  deriving (Eq, Show)
instance Exception TypeIdentityFailure

-- Only this module issues the evidence pairing a type identity with its
-- selected immutable interfaces and actual GHC parent declaration.
data ResolvedTypeIdentity = ResolvedTypeIdentity IdentityResolver TyCon TypeIdentity

resolvedTypeIdentity :: ResolvedTypeIdentity -> TypeIdentity
resolvedTypeIdentity (ResolvedTypeIdentity _ _ identity) = identity

resolveTypeIdentity :: IdentityResolver -> TyCon -> Either TypeIdentityFailure TypeIdentity
resolveTypeIdentity resolver tc = resolvedTypeIdentity <$> resolveTypeIdentityEvidence resolver tc

resolveTypeIdentityEvidence :: IdentityResolver -> TyCon -> Either TypeIdentityFailure ResolvedTypeIdentity
resolveTypeIdentityEvidence resolver tc = do
  let name = tyConName tc
      parent = maybe tc dataConTyCon (isPromotedDataCon_maybe tc)
      parentName = tyConName parent
  symbol <- maybe (Left (MissingTypeOwner (qualifiedName name))) Right (nameSymbolIdentity (if isDataOcc (nameOccName name) then "data" else "type") name)
  version <- if isWiredInName parentName then Right WiredIn else do
    owner <- maybe (Left (MissingTypeOwner (qualifiedName parentName))) Right (nameModule_maybe parentName)
    ifaces <- case ownerInterfaces owner resolver of
      [] -> Left (MissingTypeInterface symbol)
      selected -> Right selected
    versions <- traverse (\iface -> do
      (_,Fingerprint high low) <- maybe (Left (MissingTypeDeclarationHash symbol)) Right
        (mi_hash_fn (mi_final_exts iface) (nameOccName parentName))
      pure (GhcAbi high low)) ifaces
    case Set.toAscList (Set.fromList versions) of
      [selected] -> pure selected
      distinct -> Left (AmbiguousTypeDeclarationHash symbol distinct)
  pure (ResolvedTypeIdentity resolver tc (TypeIdentity symbol version))

-- The compiler declaration and its issued identity remain one evidence value
-- through executable projection and metadata publication.
data IssuedConstructor = IssuedConstructor
  { issuedIdentityResolver :: IdentityResolver
  , issuedDataCon :: DataCon
  , issuedConstructorIdentity :: ConstructorIdentity
  , issuedConstructorHostId :: Word64
  }

issueConstructor :: IdentityResolver -> DataCon -> Either TypeIdentityFailure IssuedConstructor
issueConstructor resolver dc = do
  family <- resolveTypeIdentityEvidence resolver (dataConTyCon dc)
  issueConstructorWithFamily family dc

issueConstructorWithFamily :: ResolvedTypeIdentity -> DataCon -> Either TypeIdentityFailure IssuedConstructor
issueConstructorWithFamily (ResolvedTypeIdentity resolver parentTyCon family) dc = do
  symbol <- maybe (Left (MissingTypeOwner (qualifiedName (dataConName dc)))) Right
    (nameSymbolIdentity "constructor" (dataConName dc))
  let parent = typeSymbol family
  if (symbolUnit symbol,symbolModule symbol) /= (symbolUnit parent,symbolModule parent)
    then Left (ConstructorParentOwnerMismatch symbol parent) else pure ()
  actualParent <- maybe (Left (MissingTypeOwner (qualifiedName (tyConName (dataConTyCon dc))))) Right
    (nameSymbolIdentity "type" (tyConName (dataConTyCon dc)))
  if actualParent /= parent || dataConTyCon dc /= parentTyCon then Left (ConstructorParentIdentityMismatch family (TypeIdentity actualParent (typeVersion family)))
    else pure ()
  let identity = ConstructorIdentity symbol family
      bytes = BS.pack (map (fromIntegral . fromEnum) "tidepool-constructor-id/v1\0")
        <> toStrictByteString (encodeConstructorIdentity identity)
      digest = SHA256.hash bytes
      hashed = BS.foldl' (\acc byte -> (acc `shiftL` 8) .|. fromIntegral byte) 0 (BS.take 7 digest)
      host = if isWiredInName (dataConName dc) then varId (dataConWorkId dc)
        else (0xFE `shiftL` 56) .|. hashed
  pure (IssuedConstructor resolver dc identity host)

wiredInConstructor :: DataCon -> Either TypeIdentityFailure IssuedConstructor
wiredInConstructor = issueConstructor (IdentityResolver [])

-- | Census of successful raw-projection constructor evidence only. A wired-in
-- family never demands the resolver map, so its reference stays unobserved.
-- Non-wired issuance has already traversed the selected owner's alternatives
-- and forced each interface to obtain its declaration hash. No other owner
-- row, interface payload, or dormant resolver is evaluated by this observer.
-- Indexed owners count visible keys per resolver, including all snapshots.
data ResolverCensus = ResolverCensus
  { resolverReferences :: !Int
  , resolverUnobservedReferences :: !Int
  , resolverObservedIndices :: !Int
  , resolverIndexedOwners :: !Int
  , resolverDemandedOwnerRows :: !Int
  , resolverDemandedAlternatives :: !Int
  , resolverDistinctDemandedInterfaces :: !Int
  } deriving (Eq, Show)

data ObservedResolver = ObservedResolver
  (StableName IdentityResolver) IdentityResolver (Set.Set Module)

data ObservedInterface = ObservedInterface (StableName ModIface) ModIface

data ResolverCensusState = ResolverCensusState
  { censusReferenceCount :: !Int
  , censusUnobservedReferenceCount :: !Int
  , censusIndices :: !(IntMap.IntMap [ObservedResolver])
  , censusInterfaces :: !(IntMap.IntMap [ObservedInterface])
  , censusAlternativeCount :: !Int
  }

-- StableName equality, not its hash, decides identity. Buckets and their actual
-- subjects live only through this census; nothing is attached to compiler facts.
censusIssuedResolvers :: [IssuedConstructor] -> IO ResolverCensus
censusIssuedResolvers issued = do
  counted <- foldM observe (ResolverCensusState
    { censusReferenceCount = 0
    , censusUnobservedReferenceCount = 0
    , censusIndices = IntMap.empty
    , censusInterfaces = IntMap.empty
    , censusAlternativeCount = 0
    }) issued
  let observed = concat (IntMap.elems (censusIndices counted))
      physicalInterfaces = concat (IntMap.elems (censusInterfaces counted))
      !entries = sum [Set.size (Set.fromList (concatMap moduleEnvKeys snapshots))
        | ObservedResolver _ (IdentityResolver snapshots) _ <- observed]
      !owners = sum [Set.size rows | ObservedResolver _ _ rows <- observed]
  pure ResolverCensus
    { resolverReferences = censusReferenceCount counted
    , resolverUnobservedReferences = censusUnobservedReferenceCount counted
    , resolverObservedIndices = length observed
    , resolverIndexedOwners = entries
    , resolverDemandedOwnerRows = owners
    , resolverDemandedAlternatives = censusAlternativeCount counted
    , resolverDistinctDemandedInterfaces = length physicalInterfaces
    }
 where
  unobserved counted = counted
    { censusUnobservedReferenceCount = censusUnobservedReferenceCount counted + 1 }
  observe prior constructor = do
    let counted = prior {censusReferenceCount = censusReferenceCount prior + 1}
    case typeVersion (constructorType (issuedConstructorIdentity constructor)) of
      WiredIn -> pure (unobserved counted)
      GhcAbi _ _ -> do
        let rows = issuedIdentityResolver constructor
            owner = nameModule_maybe (tyConName (dataConTyCon (issuedDataCon constructor)))
        -- Successful non-wired issuance proves these evaluations have occurred.
        -- The impossible missing-owner branch records no fabricated coverage.
        case owner of
          Nothing -> pure (unobserved counted)
          Just selected -> do
            key <- rows `seq` makeStableName rows
            let bucket = IntMap.findWithDefault [] (hashStableName key) (censusIndices counted)
                known = [owners | ObservedResolver previous _ owners <- bucket, previous == key]
            if any (Set.member selected) known then pure counted
            else case ownerInterfaces selected rows of
              [] -> pure (unobserved counted)
              demanded -> do
                nextInterfaces <- foldM observeInterface (censusInterfaces counted) demanded
                let nextBucket = case known of
                      [] -> ObservedResolver key rows (Set.singleton selected) : bucket
                      _ -> [if previous == key then ObservedResolver previous held (Set.insert selected owners)
                            else existing
                           | existing@(ObservedResolver previous held owners) <- bucket]
                pure counted
                  { censusIndices = IntMap.insert (hashStableName key) nextBucket (censusIndices counted)
                  , censusInterfaces = nextInterfaces
                  , censusAlternativeCount = censusAlternativeCount counted + length demanded
                  }
  observeInterface known iface = do
    key <- iface `seq` makeStableName iface
    let bucket = IntMap.findWithDefault [] (hashStableName key) known
    pure $ if any (\(ObservedInterface previous _) -> previous == key) bucket then known
      else IntMap.insert (hashStableName key) (ObservedInterface key iface : bucket) known
