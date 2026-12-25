module Tidepool.PreparedSites
  ( PreparedSite(..)
  , PreparedSiteEnvironment, resolvePreparedSiteEnvironment
  , preparedSiteRequestAuthority
  , PreparedSiteDependencies, preparedSiteDependenciesMatch, preparedSiteDependenciesEquivalent
  , PreparedSiteDependencyKey, preparedSiteDependencyKey
  , OrderedAlternatives, emptyOrderedAlternatives, singletonOrderedAlternative
  , orderedAlternatives, orderedAlternativeCandidates, orderedAlternativeCount, nullOrderedAlternatives, dropUnindexedAlternatives
  , insertOrderedAlternative, mergeOrderedAlternatives, insertPreferredAlternative
  , PreparedSiteAcquisition, acquirePreparedSitesWithDependencies, completePreparedSites
  , resolveRequestSiteTyCon
  , SiteRejection(..)
  , lookupPreparedVerb
  , resolvePreparedSiblings
  , resolvePreparedInterfaceSiblings
  , preparedExecutableDependencies
  , IntrinsicCensus, censusPreparedIntrinsics, intrinsicFree, intrinsicNames
  , requestReplyIndex
  ) where

import Control.Exception (evaluate, throwIO)
import Control.Monad (forM, forM_, guard, unless, when)
import Control.Monad.State.Strict
import Data.Bits ((.&.), (.|.), shiftL)
import Data.ByteString qualified as BS
import Crypto.Hash.SHA256 qualified as SHA256
import Codec.CBOR.Encoding qualified as CBOR
import Codec.CBOR.Write (toStrictByteString)
import Data.Foldable (fold, toList, foldl')
import Data.Sequence qualified as Seq
import Data.Functor.Const (Const(..))
import Data.Functor.Identity (Identity(..))
import Data.List (find, nub)
import Data.Map.Strict (Map)
import Data.Map.Strict qualified as Map
import Data.Set qualified as Set
import Data.Text qualified as T
import Data.Word (Word64)
import GHC.Core
import GHC.Core.Subst (cloneBndrs, mkEmptySubst, substExpr, extendIdSubst, extendSubst)
import GHC.Core.FVs (exprFreeVars)
import GHC.Core.TyCo.FVs (tyConsOfType, tyCoVarsOfType)
import GHC.Types.Unique.Set (nonDetEltsUniqSet)
import GHC.Types.Var.Env (mkInScopeSet)
import GHC.Types.Var.Set (elemVarSet, subVarSet, unionVarSets)
import GHC.Core.Make (mkCoreConApps)
import GHC.Builtin.Types (intDataCon, intTy, mkListTy, mkPromotedListTy, liftedTypeKind, manyDataConTy)
import GHC.Core.TyCo.Rep (Type(..), Scaled(..))
import GHC.Core.TyCo.Subst (substTyWith)
import GHC.Core.Coercion
  ( Role(Nominal, Representational), mkSymCo, mkUnbranchedAxInstCo )
import GHC.Core.Utils (exprType, mkCast)
import GHC.Data.FastString (LexicalFastString(..), fsLit, mkFastString, unpackFS)
import GHC.Types.Unique.Supply (UniqSupply, initUs, mkSplitUniqSupply, takeUniqFromSupply)
import GHC.Core.Type
  ( mkTyConApp, splitTyConApp_maybe
  , isLiftedTypeKind, typeKind )
import GHC.Core.TyCo.Compare (eqType)
import GHC.Core.TyCon (TyCon, isNewTyCon, newTyConCo, tyConArity, tyConDataCons, tyConRoles, tyConTyVars, tyConName, isDataTyCon)
import GHC.Core.DataCon
  ( DataCon, dataConOrigResTy, dataConName, dataConWorkId, dataConWrapId_maybe
  , dataConInstOrigArgTys, dataConUnivTyVars, isVanillaDataCon )
import GHC.Driver.Env (HscEnv, hsc_HPT, hsc_HUG, hsc_home_unit, hscEPS, lookupType)
import GHC.Types.TyThing.Ppr (pprTyThingInContext)
import GHC.Types.TyThing (TyThing (..))
import GHC.Iface.Type (ShowForAllFlag (..), ShowHowMuch (..), ShowSub (..))
import GHC.Types.Literal (LitNumType (..), Literal (..))
import GHC.Types.Name (Name, isSystemName, nameModule_maybe, nameOccName, nameUnique)
import GHC.Types.Name.Occurrence (OccName, fieldOcc_maybe, mkTcOcc, mkVarOcc, occNameFS, occNameString)
import GHC.Types.Id (Id, idMult, idName, isJoinId, mkSysLocal)
import GHC.Types.Var (varType)
import GHC.Utils.Fingerprint (Fingerprint)
import GHC.Utils.Outputable (SDocContext(sdocSuppressUniques), defaultSDocContext, ppr, renderWithContext)
import GHC.Data.Maybe (MaybeErr(Succeeded, Failed))
import GHC.Types.PkgQual (PkgQual(NoPkgQual))
import GHC.Iface.Env (lookupOrig)
import GHC.Iface.Load (importDecl)
import GHC.Unit.Home.ModInfo (HomeModInfo(..), lookupHpt, lookupHptByModule)
import GHC.Unit.Home (isHomeUnit, mkHomeModule)
import GHC.Unit.Finder (FindResult(..), findImportedModule)
import GHC.Unit.Module (Module, ModuleName, mkModuleName, moduleName, moduleNameString, moduleUnit)
import GHC.Unit.Module.ModDetails (md_types)
import GHC.Unit.Module.ModIface (mi_module, mi_iface_hash, mi_final_exts, mi_decls)
import GHC.Unit.External (ExternalPackageState(eps_PIT))
import GHC.Unit.Env (lookupHugByModule)
import GHC.Unit.Module.Env (lookupModuleEnv)
import GHC.Iface.Syntax (IfaceDecl(..), ifaceDeclImplicitBndrs)
import GHC.Types.TypeEnv (typeEnvIds, lookupTypeEnv)
import GHC.Tc.Utils.Monad (initIfaceLoad)
import GHC.Types.Unique (getKey)
import Tidepool.CheckedCell (captureCheckedTypeWitness, captureRequestTypeSignatures)
import Tidepool.ConstructorIdentity (IdentityResolver)
import Tidepool.SiteClassifier
import Tidepool.EffectSchema
import Tidepool.ExecutionEncode (encodeSymbol)
import Tidepool.ExecutionSchema (SymbolIdentity(..))
import Tidepool.Identity (binderQualName, nameSymbolIdentity, nameSymbolWithFallback)
import Tidepool.TypeSyntaxIdentity (encodeTypeSyntaxIdentity, TypeSyntaxIdentityError)
import Tidepool.TypePolicy
  ( TypeGraph, TypeGraphBuilder, TypeNodeId, emptyTypeGraphBuilder
  , finishTypeGraph, internType, modulesOfType
  , nominalHeadsOfType
  )

-- | The preparation owner inspects every typed Core occurrence. This census
-- permits the stable cache only when neither elaboration nor reply carriers
-- depend on the admitted interface environment. Constructors are private.
data IntrinsicCensus = IntrinsicCensus Bool [Name] [Id]

intrinsicFree :: IntrinsicCensus -> Bool
intrinsicFree (IntrinsicCensus dependent _ _) = not dependent

intrinsicNames :: IntrinsicCensus -> [Name]
intrinsicNames (IntrinsicCensus _ names _) = names

censusPreparedIntrinsics :: [TyCon] -> [CoreBind] -> IntrinsicCensus
censusPreparedIntrinsics tycons bindings = IntrinsicCensus dependent names surfaces
  where
    identifiers = concatMap bindingIds bindings
      ++ [dataConWorkId constructor | tycon <- tycons, isDataTyCon tycon
          , constructor <- tyConDataCons tycon]
    types = concatMap bindingTypes bindings ++ map varType identifiers
    surfaces = filter (maybe False (const True) . lookupPreparedVerb) identifiers
    names = nub (map idName surfaces)
    dependent = not (null surfaces) || any protected identifiers
      || any hasCarrier types
    hasCarrier = any carrier . nonDetEltsUniqSet . tyConsOfType
    carrier tycon = defining (tyConName tycon) "Tidepool.Internal.RequestSite" "RequestSite"
    protected identifier = mayBeProtectedName (idName identifier)
      || any (uncurry (defining (idName identifier)))
      [("Tidepool.Actor.Source", "installSource"),
       ("Tidepool.Actor.Source", "attachSource")]
    defining name owner occurrence =
      occNameString (nameOccName name) == occurrence
      && maybe False ((== owner) . moduleNameString . moduleName) (nameModule_maybe name)
    bindingIds binding = concatMap (\(binder, body) -> binder : exprIds body) (pairs binding)
    bindingTypes binding = concatMap (exprTypes . snd) (pairs binding)
    pairs (NonRec binder rhs) = [(binder, rhs)]
    pairs (Rec entries) = entries
    exprIds expression = case expression of
      Var identifier | isId identifier -> [identifier]
      App function argument -> exprIds function ++ exprIds argument
      Lam binder body -> [binder | isId binder] ++ exprIds body
      Let binding body -> bindingIds binding ++ exprIds body
      Case scrutinee binder _ alternatives -> binder : exprIds scrutinee
        ++ concat [filter isId binders ++ exprIds body | Alt _ binders body <- alternatives]
      Cast body _ -> exprIds body
      Tick _ body -> exprIds body
      _ -> []
    exprTypes expression = case expression of
      Type ty -> [ty]
      App function argument -> exprTypes function ++ exprTypes argument
      Lam _ body -> exprTypes body
      Let binding body -> bindingTypes binding ++ exprTypes body
      Case scrutinee _ result alternatives -> result : exprTypes scrutinee
        ++ concat [exprTypes body | Alt _ _ body <- alternatives]
      Cast body _ -> exprTypes body
      Tick _ body -> exprTypes body
      _ -> []

data SiteAuthority = SiteAuthority
  { requestSiteTyCon :: Maybe TyCon
  , responseResultTyCon :: Maybe TyCon
  , progressStateTyCon :: Maybe TyCon
  , protectedProgressIds :: Set.Set Word64
  , trustedProgressOwners :: Set.Set Word64
  }

-- These keys describe the resolver's closed authority vocabulary. A Name in
-- a dependency query is the original GHC identity, not a printed spelling.
data ProgressAuthority
  = ReportProgress | PollProgress | AwaitProgressAfter | ProgressSource
  deriving (Eq, Ord)

data AuthorityDeclaration
  = RequestCarrier | ResponseWrapper | ProgressWrapper | ReplyConstructors | WatchConstructors
  | ProgressHelper ProgressAuthority | ProtectedDeclaration String String Bool
  | InstallSource | AttachSource
  deriving (Eq, Ord)

data DeclarationIdentity
  = NominalIdentity TyCon
  | ValueIdentity Id

data DependencyFact
  = MissingModule ModuleName
  | MissingDeclaration !Module !Fingerprint !Name
  | KnownDeclaration !Module !Fingerprint !DeclarationIdentity
  | MembershipFact !Bool [DependencyFact]
  | SignatureOwnerFact !Module
  | NoSelectedSibling
  | UnverifiableDependency

sameDependencyFact :: DependencyFact -> DependencyFact -> Bool
sameDependencyFact (MissingModule a) (MissingModule b) = a == b
sameDependencyFact (MissingDeclaration a version name) (MissingDeclaration b version' name') =
    a == b && version == version' && name == name'
sameDependencyFact (KnownDeclaration a version identity) (KnownDeclaration b version' identity') =
    a == b && version == version' && sameIdentity identity identity'
    where
      sameIdentity (NominalIdentity x) (NominalIdentity y) = tyConName x == tyConName y
      sameIdentity (ValueIdentity x) (ValueIdentity y) = idName x == idName y
        && eqType (varType x) (varType y)
      sameIdentity _ _ = False
sameDependencyFact (MembershipFact value facts) (MembershipFact value' facts') =
    value == value' && length facts == length facts'
      && and (zipWith sameDependencyFact facts facts')
sameDependencyFact (SignatureOwnerFact a) (SignatureOwnerFact b) = a == b
sameDependencyFact NoSelectedSibling NoSelectedSibling = True
  -- A failed declaration load is not evidence that authority is absent.
sameDependencyFact UnverifiableDependency _ = False
sameDependencyFact _ UnverifiableDependency = False
sameDependencyFact _ _ = False

data DependencyQuery
  = NominalQuery AuthorityDeclaration
  | ProtectedQuery Name
  | TrustedQuery Name
  | SiblingQuery Name
  | SignatureOwnerQuery
  deriving (Eq, Ord)

-- | One coordinator-owned resolved interface context. Its lookup tables are
-- acquired once after interface publication; only queries actually consumed
-- by elaboration are retained in a module's dependency witness.
data PreparedSiteEnvironment = PreparedSiteEnvironment
  { environmentAuthority :: SiteAuthority
  , environmentDeclarations :: Map AuthorityDeclaration (Maybe TyThing, DependencyFact)
  , environmentRecoveredSiblings :: Map String (Maybe Id, DependencyFact)
  , environmentInterfaceSiblings :: Map String Id
  , environmentVersion :: Module -> Maybe Fingerprint
  , environmentSignatureContext :: HscEnv
  }

-- | An immutable query recipe and its exact observations. Keeping original
-- owned siblings preserves the existing owned/imported/HPT/recovered order.
data PreparedSiteDependencies = PreparedSiteDependencies
  (Map String Id) (Map DependencyQuery DependencyFact)

preparedSiteRequestAuthority :: PreparedSiteEnvironment -> Maybe TyCon
preparedSiteRequestAuthority = requestSiteTyCon . environmentAuthority

preparedSiteDependenciesMatch :: PreparedSiteEnvironment -> Map String Id
  -> PreparedSiteDependencies -> Bool
preparedSiteDependenciesMatch environment imported (PreparedSiteDependencies owned facts) =
  Map.foldrWithKey (\query previous rest -> rest
    && sameDependencyFact previous (observeDependency environment owned imported query)) True facts

-- | Deduplicate alternatives by the consumed observations, not by all owned
-- siblings or the ambient interface roster. Unverifiable facts never match.
preparedSiteDependenciesEquivalent :: PreparedSiteDependencies -> PreparedSiteDependencies -> Bool
preparedSiteDependenciesEquivalent (PreparedSiteDependencies _ facts)
    (PreparedSiteDependencies _ facts') =
  Map.keysSet facts == Map.keysSet facts'
    && and (Map.elems (Map.intersectionWith sameDependencyFact facts facts'))

-- A necessary observation key, never proof of equivalence. In particular a
-- value declaration's Type is omitted: eqType-equivalent types need not share
-- syntax, rendering or an allocation. Exact comparison remains inside buckets.
data DependencyObservation
  = MissingModuleObservation ModuleName
  | MissingDeclarationObservation Module Fingerprint Name
  | NominalObservation Module Fingerprint Name
  | ValueObservation Module Fingerprint Name
  | MembershipObservation Bool [DependencyObservation]
  | SignatureOwnerObservation Module
  | NoSelectedSiblingObservation
  deriving (Eq, Ord)

newtype PreparedSiteDependencyKey = PreparedSiteDependencyKey
  [(DependencyQuery, DependencyObservation)] deriving (Eq, Ord)

preparedSiteDependencyKey :: PreparedSiteDependencies -> Maybe PreparedSiteDependencyKey
preparedSiteDependencyKey (PreparedSiteDependencies _ facts) =
  PreparedSiteDependencyKey <$> traverse (\(query, fact) -> (query,) <$> observation fact)
    (Map.toAscList facts)
 where
  observation fact = case fact of
    MissingModule owner -> Just (MissingModuleObservation owner)
    MissingDeclaration owner version name -> Just (MissingDeclarationObservation owner version name)
    KnownDeclaration owner version (NominalIdentity tycon) ->
      Just (NominalObservation owner version (tyConName tycon))
    KnownDeclaration owner version (ValueIdentity identifier) ->
      Just (ValueObservation owner version (idName identifier))
    MembershipFact member nested -> MembershipObservation member <$> traverse observation nested
    SignatureOwnerFact owner -> Just (SignatureOwnerObservation owner)
    NoSelectedSibling -> Just NoSelectedSiblingObservation
    UnverifiableDependency -> Nothing

-- Persistent completion order and a collision index share the same immutable
-- values. A Nothing key means the exact predicate cannot match that value;
-- failed observations are not interchangeable with proven absence.
data OrderedAlternatives key value = OrderedAlternatives
  !(Seq.Seq (Maybe key, value)) !(Map key (Seq.Seq value)) !Bool

emptyOrderedAlternatives :: OrderedAlternatives key value
emptyOrderedAlternatives = OrderedAlternatives Seq.empty Map.empty False

singletonOrderedAlternative :: Maybe key -> value -> OrderedAlternatives key value
singletonOrderedAlternative key value = OrderedAlternatives (Seq.singleton (key,value))
  (maybe Map.empty (\bucket -> Map.singleton bucket (Seq.singleton value)) key)
  (case key of Nothing -> True; Just _ -> False)

orderedAlternatives :: OrderedAlternatives key value -> [value]
orderedAlternatives (OrderedAlternatives order _ _) = map snd (toList order)

orderedAlternativeCandidates :: Ord key => key -> OrderedAlternatives key value -> [value]
orderedAlternativeCandidates key (OrderedAlternatives _ buckets _) =
  maybe [] toList (Map.lookup key buckets)

orderedAlternativeCount :: OrderedAlternatives key value -> Int
orderedAlternativeCount (OrderedAlternatives order _ _) = Seq.length order

nullOrderedAlternatives :: OrderedAlternatives key value -> Bool
nullOrderedAlternatives (OrderedAlternatives order _ _) = Seq.null order

dropUnindexedAlternatives :: OrderedAlternatives key value -> OrderedAlternatives key value
dropUnindexedAlternatives original@(OrderedAlternatives order buckets unknown)
  | not unknown = original
  | otherwise = OrderedAlternatives
      (Seq.filter (\(key,_) -> case key of Just _ -> True; Nothing -> False) order) buckets False

-- The issuer must ensure equivalent values have equal Just keys. A bucket hit
-- only narrows the search; the existing exact predicate decides reuse. The
-- count records actual predicate calls, including collisions and early hits.
insertOrderedAlternative :: Ord key => (value -> value -> Bool) -> Maybe key -> value
  -> OrderedAlternatives key value -> (OrderedAlternatives key value, Int)
insertOrderedAlternative equivalent key value original@(OrderedAlternatives order buckets unknown) =
  let candidates = maybe Seq.empty (\bucket -> Map.findWithDefault Seq.empty bucket buckets) key
      scan count pending = count `seq` case Seq.viewl pending of
        Seq.EmptyL -> (False,count)
        previous Seq.:< rest -> if equivalent value previous
          then (True,count+1) else scan (count+1) rest
      (found, comparisons) = scan 0 candidates
  in if found then (original,comparisons) else
    (OrderedAlternatives (order Seq.|> (key,value))
      (case key of
        Nothing -> buckets
        Just bucket -> Map.alter (Just . (Seq.|> value) . maybe Seq.empty id) bucket buckets)
      (unknown || case key of Nothing -> True; Just _ -> False)
    ,comparisons)

mergeOrderedAlternatives :: Ord key => (value -> value -> Bool)
  -> OrderedAlternatives key value -> OrderedAlternatives key value
  -> (OrderedAlternatives key value, Int)
mergeOrderedAlternatives equivalent earlier (OrderedAlternatives later _ _) =
  foldl' (\(known,count) (key,value) ->
    let (next,added) = insertOrderedAlternative equivalent key value known
        total = count + added
    in next `seq` total `seq` (next,total)) (earlier,0) later

-- Canonical decoded-body fallback: keep the first unverifiable result only
-- while no reusable view exists. A reusable view replaces that fallback.
insertPreferredAlternative :: Ord key => (value -> value -> Bool) -> Bool -> Maybe key -> value
  -> OrderedAlternatives key value -> (OrderedAlternatives key value, Int)
insertPreferredAlternative equivalent reusable key value earlier
  | not reusable = if nullOrderedAlternatives earlier
      then (singletonOrderedAlternative Nothing value,0) else (earlier,0)
  | otherwise = insertOrderedAlternative equivalent key value (dropUnindexedAlternatives earlier)

resolvePreparedSiteEnvironment :: HscEnv -> IO PreparedSiteEnvironment
resolvePreparedSiteEnvironment env = do
  declarations <- Map.fromList <$> traverse resolveAuthority authorityDeclarations
  recovered <- Map.fromList <$> traverse resolveSibling sitedVerbs
  external <- hscEPS env
  -- Preserve the selected HOME and declaration precedence. The captured PIT
  -- supplies a fallback only for the particular sibling being observed.
  let versionFor owner
        | Just home <- lookupHptByModule (hsc_HPT env) owner = Just (fingerprint (hm_iface home))
        | Just version <- Map.lookup owner declarationVersions = Just version
        | otherwise = fingerprint <$> lookupModuleEnv (eps_PIT external) owner
      fingerprint = mi_iface_hash . mi_final_exts
      declarationVersions = Map.fromList
        [(owner, version) | fact <- map snd (Map.elems declarations) ++ map snd (Map.elems recovered)
          , (owner, version) <- case fact of
              KnownDeclaration owner version _ -> [(owner, version)]
              MissingDeclaration owner version _ -> [(owner, version)]
              _ -> []]
      tycon role = case fst (declarations Map.! role) of
        Just (ATyCon original) -> Just original
        _ -> Nothing
      identifier role = case fst (declarations Map.! role) of
        Just (AnId original) -> [original]
        _ -> []
      constructors original =
        [ identifier'
        | tycon' <- maybe [] (:[]) original
        , constructor <- tyConDataCons tycon'
        , occNameString (nameOccName (dataConName constructor)) `elem` rawProtectedOccurrences
        , identifier' <- dataConWorkId constructor : maybe [] (:[]) (dataConWrapId_maybe constructor)
        ]
      raw = concatMap (constructors . tycon)
        ([ReplyConstructors, WatchConstructors] ++ protectedConstructorDeclarations)
      sited = concatMap (identifier . ProgressHelper) progressAuthorities
        ++ concatMap identifier protectedHelperDeclarations
      sources = identifier InstallSource ++ identifier AttachSource
      key = getKey . nameUnique . idName
      authority = SiteAuthority (tycon RequestCarrier) (tycon ResponseWrapper) (tycon ProgressWrapper)
        (Set.fromList (map key (raw ++ sited))) (Set.fromList (map key (raw ++ sited ++ sources)))
  pure (PreparedSiteEnvironment authority declarations recovered
    (resolvePreparedInterfaceSiblings env) versionFor env)
  where
    resolveAuthority role = do
      let (owner, occurrence, nominal) = authorityDeclaration role
      result <- resolveDeclaration env owner occurrence nominal
      pure (role, result)
    resolveSibling spec = do
      (thing, fact) <- resolveDeclaration env (vsSitedModule spec) (mkVarOcc (vsSitedName spec)) False
      let sibling = case thing of
            Just (AnId original) -> Just original
            _ -> Nothing
      pure (verbKey spec, (sibling, fact))

authorityDeclarations :: [AuthorityDeclaration]
authorityDeclarations = [RequestCarrier, ResponseWrapper, ProgressWrapper, ReplyConstructors,
  WatchConstructors] ++ map ProgressHelper progressAuthorities
    ++ protectedConstructorDeclarations ++ protectedHelperDeclarations ++ [InstallSource, AttachSource]

progressAuthorities :: [ProgressAuthority]
progressAuthorities = [ReportProgress, PollProgress, AwaitProgressAfter, ProgressSource]

progressVerb :: ProgressAuthority -> String
progressVerb role = case role of
  ReportProgress -> "reportRequestProgress"
  PollProgress -> "pollProgress"
  AwaitProgressAfter -> "after"
  ProgressSource -> "progressSource"

rawProtectedOccurrences :: [String]
rawProtectedOccurrences =
  [ "PublishProgressWith", "ObserveProgressWith", "ObserveWatchProgressWith"
  , "SubmitRequestWith", "ObserveResponseWith", "ObserveWatchResponseWith"
  , "AgentSessionPublishResponseWith", "AgentSessionPublishProgressResponseWith"
  , "ActorStartWith", "ActorWaitWith", "ActorPollWith", "ActorPublishExitWith"
  ]

protectedConstructorDeclarations :: [AuthorityDeclaration]
protectedConstructorDeclarations =
  [ ProtectedDeclaration "Tidepool.Effects.Core" "AgentSession" True
  , ProtectedDeclaration "Tidepool.Effects.Core" "Actor" True
  , ProtectedDeclaration "Tidepool.Effects.Core" "ActorKernel" True
  ]

protectedHelperDeclarations :: [AuthorityDeclaration]
protectedHelperDeclarations =
  [ ProtectedDeclaration "Tidepool.Agent.Reply.Internal" "submitRequest" False
  , ProtectedDeclaration "Tidepool.Actors.Internal.Agent" "requestConfiguredSited" False
  , ProtectedDeclaration "Tidepool.Agent.Session" "publishResponse" False
  , ProtectedDeclaration "Tidepool.Agent.Session" "publishProgressResponse" False
  , ProtectedDeclaration "Tidepool.Actor" "startActorWithSite" False
  ] ++ [ProtectedDeclaration (vsSitedModule spec) (vsSitedName spec) False
         | spec <- sitedVerbs, vsName spec `elem`
           ["request", "requestWithReplyTool", "requestWithProgress", "requestWithProgressInto", "pollResponse", "response", "settledResponse", "result", "settlement", "settlementSource"
           , "startActor", "startUnitActor", "runActor", "awaitExit", "pollExit"
           , "start", "finish", "forwardResult", "progress"]]

authorityDeclaration :: AuthorityDeclaration -> (String, OccName, Bool)
authorityDeclaration role = case role of
  ProtectedDeclaration owner occurrence nominal' -> (owner,
    if nominal' then mkTcOcc occurrence else mkVarOcc occurrence, nominal')
  RequestCarrier -> nominal "Tidepool.Internal.RequestSite" "RequestSite"
  ResponseWrapper -> nominal "Tidepool.Agent.Reply.Internal" "ResponseResult"
  ProgressWrapper -> nominal "Tidepool.Agent.Reply.Internal" "ProgressState"
  ReplyConstructors -> nominal "Tidepool.Agent.Reply.Internal" "Replies"
  WatchConstructors -> nominal "Tidepool.Agent.Watch.Internal" "Watches"
  InstallSource -> value "Tidepool.Actor.Source" "installSource"
  AttachSource -> value "Tidepool.Actor.Source" "attachSource"
  ProgressHelper progress -> case find ((== progressVerb progress) . vsName) sitedVerbs of
    Just spec -> value (vsSitedModule spec) (vsSitedName spec)
    Nothing -> error "progress authority is absent from the site registry"
  where
    nominal owner occurrence = (owner, mkTcOcc occurrence, True)
    value owner occurrence = (owner, mkVarOcc occurrence, False)

-- This is the closed domain of the resolver's protected-membership query.
-- Both the intrinsic census and elaboration use it, including constructor
-- wrappers and references to already-sited helpers with no surface verb.
mayBeProtectedName :: Name -> Bool
mayBeProtectedName name = case nameModule_maybe name of
  Nothing -> False
  Just owner ->
    let spelling = moduleNameString (moduleName owner)
        occurrence = occNameString (nameOccName name)
        raw = rawProtectedOccurrences ++ map ("$W" ++) rawProtectedOccurrences
    in (spelling `elem` ["Tidepool.Agent.Reply.Internal", "Tidepool.Agent.Watch.Internal", "Tidepool.Effects.Core"]
          && occurrence `elem` raw)
       || any (\progress -> let (provider, sibling, _) = authorityDeclaration (ProgressHelper progress)
              in spelling == provider && occurrence == occNameString sibling) progressAuthorities
       || any (\declaration -> let (provider, sibling, _) = authorityDeclaration declaration
              in spelling == provider && occurrence == occNameString sibling) protectedHelperDeclarations

resolveDeclaration :: HscEnv -> String -> OccName -> Bool
  -> IO (Maybe TyThing, DependencyFact)
resolveDeclaration env spelling occurrence nominal = do
  found <- findImportedModule env (mkModuleName spelling) NoPkgQual
  case found of
    Found _ owner -> do
      name <- initIfaceLoad env (lookupOrig owner occurrence)
      let home = lookupHugByModule owner (hsc_HUG env)
          declared interface = any (\(_, declaration) -> occurrence `elem`
            (nameOccName (ifName declaration) : ifaceDeclImplicitBndrs declaration)) (mi_decls interface)
          absent = case home of
            Just entry | not (declared (hm_iface entry)) -> True
            _ -> False
      existing <- case home of
        Just entry -> pure (lookupTypeEnv (md_types (hm_details entry)) name)
        Nothing -> lookupType env name
      loaded <- case existing of
        _ | absent -> pure Nothing
        Just thing -> pure (Just thing)
        -- importDecl reads ambient EPS, not the current home declaration. A
        -- partial home type environment cannot authorize a stale typed object.
        Nothing | Just _ <- home -> pure Nothing
        Nothing -> do
          result <- initIfaceLoad env (importDecl name)
          pure $ case result of
            Succeeded thing -> Just thing
            Failed _ -> Nothing
      external <- hscEPS env
      let selected = case home of
            Just entry -> Just (hm_iface entry)
            Nothing -> lookupModuleEnv (eps_PIT external) owner
          version = mi_iface_hash . mi_final_exts <$> selected
          missing = case version of
            Just fingerprint | absent -> MissingDeclaration owner fingerprint name
            _ -> UnverifiableDependency
          result thing identity = case version of
            Just fingerprint -> (Just thing, KnownDeclaration owner fingerprint identity)
            Nothing -> (Just thing, UnverifiableDependency)
      pure $ case loaded of
        Just thing@(ATyCon tycon) | nominal, tyConName tycon == name ->
          result thing (NominalIdentity tycon)
        Just thing@(AnId identifier) | not nominal, idName identifier == name ->
          result thing (ValueIdentity identifier)
        _ -> (Nothing, missing)
    NotFound { fr_pkg = Nothing, fr_unusables = [] } ->
      pure (Nothing, MissingModule (mkModuleName spelling))
    _ -> pure (Nothing, UnverifiableDependency)

observeDependency :: PreparedSiteEnvironment -> Map String Id -> Map String Id
  -> DependencyQuery -> DependencyFact
observeDependency environment owned imported query = case query of
  SignatureOwnerQuery -> SignatureOwnerFact
    (mkHomeModule (hsc_home_unit (environmentSignatureContext environment))
      (mkModuleName "Tidepool.CheckedAnnotation"))
  NominalQuery declaration -> snd (environmentDeclarations environment Map.! declaration)
  ProtectedQuery name -> membership (protectedProgressIds authority) name
    progressDeclarations
  TrustedQuery name -> membership (trustedProgressOwners authority) name
    (progressDeclarations ++ [InstallSource, AttachSource])
  SiblingQuery surface -> case lookupPreparedVerbName surface of
    Nothing -> UnverifiableDependency
    Just spec ->
      let recovered = case Map.lookup (verbKey spec) (environmentRecoveredSiblings environment) of
            Just (Just sibling, _) | Just surfaceOwner <- nameModule_maybe surface
              , Just siblingOwner <- nameModule_maybe (idName sibling)
              , moduleUnit surfaceOwner == moduleUnit siblingOwner -> Just sibling
            _ -> Nothing
          selected = Map.lookup (verbKey spec) owned `orElse`
            Map.lookup (verbKey spec) imported `orElse`
            Map.lookup (verbKey spec) (environmentInterfaceSiblings environment) `orElse` recovered
      in case selected of
        Just sibling -> identityFact sibling
        Nothing -> case Map.lookup (verbKey spec) (environmentRecoveredSiblings environment) of
          Just (_, UnverifiableDependency) -> UnverifiableDependency
          Just (_, fact) -> MembershipFact False [fact]
          Nothing -> NoSelectedSibling
  where
    authority = environmentAuthority environment
    progressDeclarations = [ReplyConstructors, WatchConstructors]
      ++ map ProgressHelper progressAuthorities
      ++ protectedConstructorDeclarations ++ protectedHelperDeclarations
    identityFact identifier = case nameModule_maybe (idName identifier) >>= \owner ->
      (owner,) <$> environmentVersion environment owner of
        Just (owner, version) -> KnownDeclaration owner version (ValueIdentity identifier)
        Nothing -> UnverifiableDependency
    membership identifiers name declarations =
      let present = getKey (nameUnique name) `Set.member` identifiers
          relevant = [fact | declaration <- declarations
            , let (spelling, _, _) = authorityDeclaration declaration
            , maybe False ((== spelling) . moduleNameString . moduleName) (nameModule_maybe name)
            , let fact = snd (environmentDeclarations environment Map.! declaration)]
      in foldr seq (MembershipFact present relevant) relevant
    orElse (Just value) _ = Just value
    orElse Nothing alternative = alternative

-- Resolve the defining declaration through GHC's module/interface authority.
-- Projection compares this exact TyCon, never its rendered module spelling.
resolveRequestSiteTyCon :: HscEnv -> IO (Maybe TyCon)
resolveRequestSiteTyCon env = do
  (thing, _) <- resolveDeclaration env "Tidepool.Internal.RequestSite" (mkTcOcc "RequestSite") True
  pure $ case thing of
    Just (ATyCon tycon) -> Just tycon
    _ -> Nothing

data PreparedSite = PreparedSite
  { psOwner :: Id
  , psSite :: YieldSite
  , psDelivery :: SiteDelivery
  , psWireNode :: TypeNodeId
  , psInputNodes :: [TypeNodeId]
  }

data ElaborationState = ElaborationState
  { esUniques :: UniqSupply
  , esNextOrdinal :: !Word64
  , esPendingSites :: ![PendingSite]
  , esTypeGraph :: !TypeGraphBuilder
  , esRejections :: ![SiteRejection]
  , esDependencyQueries :: !(Set.Set DependencyQuery)
  }

-- | A typed site that cannot carry concrete evidence, attached to the top
-- binder containing it. Whether it is an
-- error depends on the projected target: projection raises it only when that
-- binder's body is executed by the program, so an unrelated helper never
-- rejects a program that does not use it.
--
-- Ownership by top binder is sound because elaboration runs on tidied Core:
-- the top-level binders are final, and CorePrep/STG preparation keeps a site
-- application inside the closure of the top binder that contained it.
data SiteRejection = SiteRejection
  { srBinder :: Id
  , srMessage :: String
  }

-- | Rewrite typed surface sites onto their exact generated siblings while
-- Core still carries types. The caller supplies siblings collected from
-- tidied home-module guts in dependency order. A polymorphic site is left
-- unrewritten and recorded as a 'SiteRejection' for its top binder.
--
-- Every occurrence of a prepared verb is classified exactly once: an
-- application head with its arguments (after 'stripNospecSpine'), and a bare
-- reference (an eta-reduced alias, a higher-rank argument, a verb under a
-- cast or tick) with none, which leaves its result type open. No verb reference leaves
-- elaboration without either a rewrite or a recorded rejection; projection
-- then raises only the rejections its executable closure reaches.
-- Surface bodies must delegate to their sited siblings with an unavailable
-- site argument, preserving the sibling's returning behavior. OPAQUE prevents
-- inlining but not demand analysis: a whole-body error would mark callers as
-- bottoming before this pass replaces the call.
-- | The queried objects and this witness come from the same elaboration. The
-- caller cannot supply a dependency census or replace the resolved authority.
-- Acquired Core is private until one immutable resolver completes every site.
-- Placeholder Ids are fresh compiler locals, never numeric site identities.
data PendingSite = PendingSite Id SiteBinder VerbSpec Word64
  (Word64 -> YieldSite) TypeNodeId [TypeNodeId]
data PreparedSiteAcquisition = PreparedSiteAcquisition
  [CoreBind] [PendingSite] TypeGraph [SiteRejection] PreparedSiteDependencies

-- GHC's tidyTopName assigns unique occurrences even to private tops. Fat Core
-- preserves that occurrence and field namespace, but mints a fresh GHC Unique
-- on every decode. Neither that allocation nor a filtered group index belongs
-- in site identity. Keep declared and private symbols in separate domains.
data SiteBinder
  = DeclaredBinder { siteTop :: !Id, siteSymbol :: !SymbolIdentity }
  | PrivateBinder { siteTop :: !Id, siteSymbol :: !SymbolIdentity }

siteBinder :: Module -> Id -> SiteBinder
siteBinder owner binder = case nameSymbolIdentity "value" name of
  Just symbol -> DeclaredBinder binder symbol
  Nothing -> PrivateBinder binder ((nameSymbolWithFallback (Just owner) "value" name)
    { symbolRecordParent = T.pack . unpackFS <$> fieldOcc_maybe (nameOccName name) })
  where name = idName binder

siteLabel :: SiteBinder -> T.Text
siteLabel (DeclaredBinder binder _) = binderQualName binder
siteLabel (PrivateBinder _ symbol) = symbolUnit symbol <> ":" <> symbolModule symbol
  <> "." <> symbolOccurrence symbol <> maybe "" ("@" <>) (symbolRecordParent symbol) <> " (local)"

acquirePreparedSitesWithDependencies :: PreparedSiteEnvironment
  -> Module -> Map String Id -> Map String Id -> [CoreBind] -> IO PreparedSiteAcquisition
acquirePreparedSitesWithDependencies environment owner owned imported bindings = do
  let IntrinsicCensus _ _ surfaces = censusPreparedIntrinsics [] bindings
      recovered = Map.fromList
        [(verbKey spec, sibling)
        | surface <- surfaces, Just spec <- [lookupPreparedVerb surface]
        , Just surfaceOwner <- [nameModule_maybe (idName surface)]
        , Just (Just sibling, _) <- [Map.lookup (verbKey spec) (environmentRecoveredSiblings environment)]
        , Just siblingOwner <- [nameModule_maybe (idName sibling)]
        , moduleUnit surfaceOwner == moduleUnit siblingOwner]
      siblings = Map.unions [owned, imported, environmentInterfaceSiblings environment, recovered]
  (rewritten, pending, graph, failures, queries) <-
    acquirePreparedSitesTracked (environmentSignatureContext environment)
      (environmentAuthority environment) owner siblings bindings
  -- Seal every consumed decision, including nested membership observations,
  -- while the request still owns the signature environment. Leave the GHC
  -- declarations themselves lazy.
  facts <- evaluate (Map.fromSet (observeDependency environment owned imported) queries)
  pure (PreparedSiteAcquisition rewritten pending graph failures (PreparedSiteDependencies owned facts))

completePreparedSites :: IdentityResolver -> PreparedSiteAcquisition
  -> IO ([CoreBind], [YieldSite], [PreparedSite], TypeGraph, [SiteRejection], PreparedSiteDependencies)
completePreparedSites resolver (PreparedSiteAcquisition bindings pending graph failures dependencies) = do
  issued <- forM pending $ \(PendingSite placeholder origin spec ordinal metadata wire inputs) -> do
    identity <- either throwIO pure (siteIdentity resolver graph spec origin ordinal wire inputs)
    let site = metadata identity
        literal = mkCoreConApps intDataCon [Lit (LitNumber LitNumInt (fromIntegral identity))]
    pure (placeholder, literal, site, PreparedSite (siteTop origin) site (vsDelivery spec) wire inputs)
  let free = unionVarSets [exprFreeVars rhs | binding <- bindings, rhs <- case binding of
        NonRec _ body -> [body]; Rec pairs -> map snd pairs]
      substitution = foldl' (\current (placeholder, literal, _, _) -> extendIdSubst current placeholder literal)
        (mkEmptySubst (mkInScopeSet free)) issued
      complete (NonRec binder rhs) = NonRec binder (substExpr substitution rhs)
      complete (Rec pairs) = Rec [(binder, substExpr substitution rhs) | (binder, rhs) <- pairs]
  pure (map complete bindings, [site | (_, _, site, _) <- issued],
    [site | (_, _, _, site) <- issued], graph, failures, dependencies)

-- A closed local binding can generalize even under MonoLocalBinds. Its site
-- may be concrete at every use, while unrelated parameters (including effect
-- rows) vary. Specialize only parameters fixed at every occurrence, before
-- visiting the RHS. Keep one RHS and one ordinal per authored site.
specializeLocalSite :: UniqSupply -> Id -> CoreExpr -> CoreExpr
  -> Maybe (CoreBind, CoreExpr, UniqSupply)
specializeLocalSite supply helper rhs body = do
  guard (isId helper && not (isJoinId helper) && not (null parameters) && not (null surfaces))
  first : rest <- pure (getConst (uses (\args -> Const [arguments args]) body))
  let common = foldl' (zipWith agree) first rest
      retained = [v | (v, Nothing) <- zip parameters common]
      fixed = [(v, ty) | (v, Just ty) <- zip parameters common]
  guard (not (null fixed))
  -- A use can mention a type bound below the let. Never float such a type
  -- out of scope, or fix a parameter whose kind depends on a varying one.
  let kindIndependent (v, _) = not (any (`elemVarSet` tyCoVarsOfType (varType v)) retained)
  guard (all kindIndependent fixed)
  let substitution = foldl' (\s (v,ty) -> extendSubst s v (Type ty))
        (mkEmptySubst (mkInScopeSet free)) fixed
      specialized = substExpr substitution (mkLams retained template)
      (unique, remaining) = takeUniqFromSupply supply
      local = mkSysLocal (fsLit "localSite") unique (idMult helper) (exprType specialized)
      apply args = mkApps (Var local)
        ([arg | (Nothing, arg) <- zip common args] ++ drop (length parameters) args)
      rewritten = runIdentity (uses (const (Identity apply)) body)
  guard (not (helper `elemVarSet` exprFreeVars rewritten))
  pure (NonRec local specialized, rewritten, remaining)
  where
    (parameters, template) = collectTyBinders rhs
    IntrinsicCensus _ _ surfaces = censusPreparedIntrinsics [] [NonRec helper rhs]
    free = exprFreeVars (Let (NonRec helper rhs) body)
    arguments args = take (length parameters) (map supplied args ++ repeat Nothing)
    supplied (Type ty) | tyCoVarsOfType ty `subVarSet` free = Just ty
    supplied _ = Nothing
    agree (Just a) (Just b) | eqType a b = Just a
    agree _ _ = Nothing

    -- Survey and rewrite exactly the same spines. Bare uses and missing type
    -- arguments contribute no evidence. Value partial applications, evidence,
    -- casts and nested uses stay in place.
    uses :: Applicative f => ([CoreExpr] -> f ([CoreExpr] -> CoreExpr)) -> CoreExpr -> f CoreExpr
    uses occurrence = visit
      where
        visit expression = case collectArgs expression of
          (Var f, args) | f == helper -> occurrence args <*> traverse visit args
          (headExpr, args) -> mkApps <$> descend headExpr <*> traverse visit args
        scoped bound = if helper `elem` bound then pure else visit
        descend = \case
          Cast e coercion -> (`Cast` coercion) <$> visit e
          Tick tick e -> Tick tick <$> visit e
          Lam v e -> Lam v <$> scoped [v] e
          Let binding e -> Let <$> visitBind binding <*> scoped (bindersOf binding) e
          Case e v ty alts -> Case <$> visit e <*> pure v <*> pure ty
            <*> traverse (\(Alt con vs alt) -> Alt con vs <$> scoped (v:vs) alt) alts
          atom -> pure atom
        visitBind (NonRec v e) = NonRec v <$> visit e
        visitBind binding@(Rec pairs)
          | helper `elem` bindersOf binding = pure binding
          | otherwise = Rec <$> traverse (\(v,e) -> (v,) <$> visit e) pairs

acquirePreparedSitesTracked :: HscEnv -> SiteAuthority -> Module -> Map String Id -> [CoreBind]
  -> IO ([CoreBind], [PendingSite], TypeGraph, [SiteRejection], Set.Set DependencyQuery)
acquirePreparedSitesTracked env authority owner siblings bindings = do
  uniques <- mkSplitUniqSupply 's'
  (bindings', final) <- runStateT (traverse rewriteBind bindings)
        (ElaborationState uniques 0 [] emptyTypeGraphBuilder []
          (Set.singleton (NominalQuery RequestCarrier)))
  graph <- either throwIO pure (finishTypeGraph (esTypeGraph final))
  pure ( bindings'
       , reverse (esPendingSites final)
       , graph
       , reverse (esRejections final)
       , esDependencyQueries final)
  where
    recordQuery :: DependencyQuery -> StateT ElaborationState IO ()
    recordQuery query = modify' (\state -> state
      { esDependencyQueries = Set.insert query (esDependencyQueries state) })
    recordWireQuery spec = case vsWireSource spec of
      ResponseResultEvidence -> recordQuery (NominalQuery ResponseWrapper)
      ProgressStateEvidence -> recordQuery (NominalQuery ProgressWrapper)
      _ -> pure ()
    rewriteBind (NonRec binder rhs) = NonRec binder <$> rewriteTop binder rhs
    rewriteBind (Rec pairs) = Rec <$> traverse (\(binder, rhs) ->
      (binder,) <$> rewriteTop binder rhs) pairs
    rewriteTop binder rhs = do
      modify' (\current -> current { esNextOrdinal = 0 })
      rewriteExpr (siteBinder owner binder) rhs

    rewriteExpr origin expression = case expression of
      Var surface | Just _ <- lookupPreparedVerb surface -> rewriteApplication origin expression
      Var identifier -> do
        when (mayBeProtectedName (idName identifier)) (recordQuery (ProtectedQuery (idName identifier)))
        when (getKey (nameUnique (idName identifier)) `Set.member` protectedProgressIds authority) $ do
          recordQuery (TrustedQuery (idName (siteTop origin)))
          unless (getKey (nameUnique (idName (siteTop origin))) `Set.member` trustedProgressOwners authority) $
            modify' (\current -> current
              { esRejections = SiteRejection (siteTop origin)
                  ("raw or site-aware result, exit or progress operations require compiler-issued typed helper evidence: " ++ T.unpack (siteLabel origin))
                  : esRejections current })
        pure expression
      Lit{} -> pure expression
      Type{} -> pure expression
      Coercion{} -> pure expression
      Cast body coercion -> (`Cast` coercion) <$> rewriteExpr origin body
      Tick tick body -> Tick tick <$> rewriteExpr origin body
      Lam binder body -> Lam binder <$> rewriteExpr origin body
      Let binding body -> do
        supply <- gets esUniques
        case binding of
          NonRec helper rhs
            | Just (binding', body', remaining) <- specializeLocalSite supply helper rhs body -> do
                modify' (\current -> current { esUniques = remaining })
                Let <$> rewriteNested binding' <*> rewriteExpr origin body'
          _ -> Let <$> rewriteNested binding <*> rewriteExpr origin body
      Case scrutinee binder resultType alternatives ->
        Case <$> rewriteExpr origin scrutinee <*> pure binder <*> pure resultType
          <*> traverse rewriteAlt alternatives
      App{} -> rewriteApplication origin expression
      where
        rewriteNested (NonRec binder rhs) = NonRec binder <$> rewriteExpr origin rhs
        rewriteNested (Rec pairs) = Rec <$> traverse (\(binder, rhs) ->
          (binder,) <$> rewriteExpr origin rhs) pairs
        rewriteAlt (Alt con binders rhs) =
          Alt con binders <$> rewriteExpr origin rhs

    rewriteApplication origin expression = do
      let (headExpr, arguments) = stripNospecSpine (collectArgs expression)
      rewrittenArguments <- traverse (rewriteExpr origin) arguments
      case headExpr of
        Var surface | Just spec <- lookupPreparedVerb surface -> do
          recordQuery (SiblingQuery (idName surface))
          let topBinder = siteTop origin
              originName = siteLabel origin
          case classifySiteOccurrence siblings spec surface rewrittenArguments of
            Left failure -> do
              modify' (\current -> current
                {esRejections = SiteRejection topBinder
                  (renderSiteFailure (T.unpack originName) spec failure) : esRejections current})
              pure (mkApps headExpr rewrittenArguments)
            Right plan -> do
              recordWireQuery spec
              forM_ (vsDerivedInput spec) $ \(_, source) -> recordWireQuery (spec { vsWireSource = source })
              case do
                wire <- siteWireType authority spec (spAnswer plan)
                derived <- case vsDerivedInput spec of
                  Nothing -> Right []
                  Just (index, source) -> case drop index (spTypeArgs plan) of
                    inputType : _ -> (:[]) <$> siteWireType authority
                      (spec { vsWireSource = source }) inputType
                    [] -> Left "derived site input names a missing type argument"
                requestTypes <- case (vsDerivedInput spec, vsDelivery spec) of
                  (Just (_, ResponseResultEvidence), DeliverExitCellFill) -> do
                    progress <- requestProgressType spec (spInputs plan)
                    Right (Just (spAnswer plan, progress))
                  _ -> Right Nothing
                carrier <- maybe (Left "missing RequestSite type authority") Right (requestSiteTyCon authority)
                -- Injection applies exactly two type arguments and one boxed Int.
                -- Prove that ABI even when the defining module was captured anew.
                let validKinds = case tyConTyVars carrier of
                      [inputsVariable, replyVariable] ->
                        eqType (varType inputsVariable) (mkListTy liftedTypeKind)
                          && eqType (varType replyVariable) liftedTypeKind
                      _ -> False
                if isNewTyCon carrier then Right ()
                  else Left "RequestSite constructor ABI must be a newtype"
                if tyConArity carrier == 2 then Right ()
                  else Left ("RequestSite constructor ABI must have exactly two indices; found "
                    ++ show (tyConArity carrier))
                if tyConRoles carrier == [Nominal, Nominal] then Right ()
                  else Left "RequestSite constructor ABI must have two nominal roles"
                if validKinds then Right ()
                  else Left "RequestSite constructor ABI indices must have kinds [Type] and Type"
                carrierConstructor <- case tyConDataCons carrier of
                  [constructor] | isVanillaDataCon constructor
                    , length (dataConUnivTyVars constructor) == 2 -> Right constructor
                  _ -> Left "RequestSite constructor ABI must have one constructor without hidden evidence"
                let reply = case vsDelivery spec of
                      DeliverExitCellFill -> spAnswer plan
                      _ -> wire
                    inputs = spInputs plan ++ derived
                    carrierType = mkTyConApp carrier [mkPromotedListTy liftedTypeKind inputs, reply]
                    carrierArguments = [mkPromotedListTy liftedTypeKind inputs, reply]
                    instantiatedResult = substTyWith (dataConUnivTyVars carrierConstructor)
                      carrierArguments (dataConOrigResTy carrierConstructor)
                    validField = case dataConInstOrigArgTys carrierConstructor carrierArguments of
                      [Scaled _ field] -> eqType field intTy
                      _ -> False
                if not (eqType instantiatedResult carrierType && validField)
                  then Left "RequestSite constructor ABI must accept exactly one Int field"
                  else if eqType carrierType (spCarrierType plan)
                    then Right (wire, inputs, requestTypes, carrier, reply)
                    else Left "site-aware sibling has another RequestSite input or reply index" of
                Left detail -> do
                  modify' (\current -> current
                    { esRejections = SiteRejection topBinder
                        (vsName spec ++ " site in " ++ T.unpack originName ++ ": " ++ detail)
                        : esRejections current })
                  pure (mkApps headExpr rewrittenArguments)
                Right (wireType, siteInputs, requestTypes, carrierTyCon, carrierReply) -> do
                  missing <- traverse freshEvidence (spMissingEvidence plan)
                  ordinal <- nextOrdinal
                  when (not (null siteInputs) || maybe False (const True) requestTypes)
                    (recordQuery SignatureOwnerQuery)
                  witnesses <- liftIO (traverse (captureCheckedTypeWitness env) siteInputs)
                  signatures <- liftIO (traverse (\(reply, progress) ->
                    captureRequestTypeSignatures env reply progress) requestTypes)
                  placeholder <- freshEvidence (Scaled manyDataConTy intTy)
                  let metadata identity = (buildYieldSite identity spec originName ordinal (spAnswer plan) siteInputs)
                        { ysInputTypeWitnesses = witnesses, ysRequestTypeSignatures = signatures }
                      -- Sites are elaborated after simplify/tidy. A newtype
                      -- worker application cannot survive into CorePrep/STG;
                      -- use its genuine representation axiom to wrap the Int.
                      carrierArguments =
                        [mkPromotedListTy liftedTypeKind siteInputs, carrierReply]
                      carrier = mkCast (Var placeholder) (mkSymCo
                        (mkUnbranchedAxInstCo Representational
                          (newTyConCo carrierTyCon) carrierArguments []))
                  current <- get
                  (wireNode, graph1) <- either (liftIO . throwIO) pure
                    (runStateT (internType wireType) (esTypeGraph current))
                  (inputNodes, graph2) <- either (liftIO . throwIO) pure
                    (runStateT (traverse internType siteInputs) graph1)
                  let pending = PendingSite placeholder origin spec ordinal metadata wireNode inputNodes
                  put current
                    { esPendingSites = pending : esPendingSites current
                    , esTypeGraph = graph2
                    }
                  current' <- get
                  let body = mkLams missing (mkApps (Var (spSibling plan))
                        (map Type (spTypeArgs plan) ++ spEvidence plan ++ map Var missing ++ carrier : spRest plan))
                      initialSubst = mkEmptySubst (mkInScopeSet (exprFreeVars body))
                      ((substitution, typeBinders), remainingUniques) = initUs (esUniques current')
                        (cloneBndrs initialSubst (spMissingTypes plan))
                  put current' {esUniques = remainingUniques}
                  pure (mkLams typeBinders (substExpr substitution body))
        _ -> do
          rewrittenHead <- rewriteExpr origin headExpr
          pure (mkApps rewrittenHead rewrittenArguments)

    freshEvidence (Scaled mult ty) = do
      current <- get
      let (unique, rest) = takeUniqFromSupply (esUniques current)
      put current {esUniques = rest}
      pure (mkSysLocal (fsLit "siteEvidence") unique mult ty)

    nextOrdinal = do
      current <- get
      let ordinal = esNextOrdinal current
      put current {esNextOrdinal = ordinal + 1}
      pure ordinal

siteWireType :: SiteAuthority -> VerbSpec -> Type -> Either String Type
siteWireType authority spec answer = case vsWireSource spec of
  SelectedAnswer -> Right answer
  ListAnswer -> Right (mkListTy answer)
  ResponseResultEvidence -> do
    response <- maybe (Left "missing ResponseResult type authority") Right
      (responseResultTyCon authority)
    Right (mkTyConApp response [answer])
  ProgressStateEvidence -> do
    progress <- maybe (Left "missing ProgressState type authority") Right
      (progressStateTyCon authority)
    Right (mkTyConApp progress [answer])

-- Only the known progress verbs expose a progress type. The shared verb table
-- must retain their exact input and answer positions before a signature issues.
requestProgressType :: VerbSpec -> [Type] -> Either String (Maybe Type)
requestProgressType spec inputs =
  -- The admitted catalogue already owns the input positions and reply source.
  -- Derive request semantics from that typed shape rather than maintaining a
  -- second verb-name roster that can omit a newly registered request producer.
  case (vsInputTypeArgs spec, vsAnswerSource spec, vsDerivedInput spec, vsListAnswer spec) of
    ([1], FirstTypeArgument, Just (0, ResponseResultEvidence), False) -> case inputs of
      [_] -> Right Nothing
      _ -> Left "request site has another live input arity"
    ([2, 0], TypeArgument 1, Just (1, ResponseResultEvidence), False) -> case inputs of
      [_, progressType] -> Right (Just progressType)
      _ -> Left "request site has another live input arity"
    _ -> Left "request site has another input or answer type shape"

-- | Exact generated siblings present in one tidied home module. Merging these
-- maps in dependency order gives later modules the real imported Ids without
-- consulting interface unfoldings or reconstructing names.
resolvePreparedSiblings :: [CoreBind] -> Map String Id
resolvePreparedSiblings = resolvePreparedSiblingIds . concatMap bindersOf

-- | Hydrated original modules supply typed sibling authority even when their
-- executable bodies are recovered from native products instead of prepared
-- again. Read only defining Ids from the current HPT; reexports and interface
-- unfoldings cannot manufacture a sibling.
resolvePreparedInterfaceSiblings :: HscEnv -> Map String Id
resolvePreparedInterfaceSiblings env = resolvePreparedSiblingIds
  [ binder
  | name <- nub (map vsSitedModule sitedVerbs)
  , Just home <- [lookupHpt (hsc_HPT env) (mkModuleName name)]
  , let owner = mi_module (hm_iface home)
  , moduleName owner == mkModuleName name
  , isHomeUnit (hsc_home_unit env) (moduleUnit owner)
  , binder <- typeEnvIds (md_types (hm_details home))
  , nameModule_maybe (idName binder) == Just owner
  ]

-- The schema matches spelling across namespaces and units. Keep the actual
-- first Id so that consumers can still verify its defining unit.
type VerbSpelling = (LexicalFastString, ModuleName)

schemaSpelling :: String -> String -> VerbSpelling
schemaSpelling owner occurrence = (LexicalFastString (mkFastString occurrence), mkModuleName owner)

nameSpelling :: Name -> Maybe VerbSpelling
nameSpelling name = do
  owner <- nameModule_maybe name
  pure (LexicalFastString (occNameFS (nameOccName name)), moduleName owner)

surfaceVerbs :: Map VerbSpelling VerbSpec
surfaceVerbs = Map.fromListWith (flip const)
  [(schemaSpelling (vsModule spec) (vsName spec), spec) | spec <- sitedVerbs]

siblingKeys :: [(VerbSpelling, String)]
siblingKeys =
  [(schemaSpelling (vsSitedModule spec) (vsSitedName spec), verbKey spec) | spec <- sitedVerbs]

siblingSpellings :: Set.Set VerbSpelling
siblingSpellings = Set.fromList (map fst siblingKeys)

resolvePreparedSiblingIds :: [Id] -> Map String Id
resolvePreparedSiblingIds identifiers = Map.fromList
  -- Replay schema order for shared siblings and repeated surface keys.
  [(key, binder) | (spelling, key) <- siblingKeys, Just binder <- [Map.lookup spelling found]]
  where
    found = collect siblingSpellings Map.empty identifiers
    collect missing seen _ | Set.null missing = seen
    collect _ seen [] = seen
    collect missing seen (binder : rest)
      | not (isSystemName name)
      , Just spelling <- nameSpelling name
      , Set.member spelling missing =
          collect (Set.delete spelling missing) (Map.insert spelling binder seen) rest
      | otherwise = collect missing seen rest
      where name = idName binder

-- | Before simplification SOURCE capture still sees surface markers. Elaborating
-- a site preserves its supplied type/evidence/value arguments and introduces
-- only fresh local binders, the sibling, and the boxed Int worker. Project that
-- dependency change using the same declared verb and actual GHC sibling owner;
-- never publish a marker as an executable Original symbol. Missing or foreign
-- siblings retain the surface so the ordinary rejection path remains visible.
preparedExecutableDependencies :: HscEnv -> [CoreBind] -> [Id] -> IO [Id]
preparedExecutableDependencies env bindings identifiers = do
  projected <- traverse project identifiers
  pure (nub (concat projected))
  where
    siblings = Map.union (resolvePreparedSiblings bindings) (resolvePreparedInterfaceSiblings env)
    project identifier = case lookupPreparedVerb identifier of
      Nothing -> pure [identifier]
      Just spec -> do
        sibling <- case Map.lookup (verbKey spec) siblings of
          Just found -> pure (Just found)
          Nothing -> do
            (thing, _) <- resolveDeclaration env (vsSitedModule spec) (mkVarOcc (vsSitedName spec)) False
            pure $ case thing of
              Just (AnId found) -> Just found
              _ -> Nothing
        pure $ case sibling of
          Just found
            | Just surfaceOwner <- nameModule_maybe (idName identifier)
            , Just siblingOwner <- nameModule_maybe (idName found)
            , moduleUnit surfaceOwner == moduleUnit siblingOwner -> [found, dataConWorkId intDataCon]
          _ -> [identifier]

lookupPreparedVerb :: Id -> Maybe VerbSpec
lookupPreparedVerb = lookupPreparedVerbName . idName

lookupPreparedVerbName :: Name -> Maybe VerbSpec
lookupPreparedVerbName name = nameSpelling name >>= (`Map.lookup` surfaceVerbs)

siteType :: Bool -> Type -> SiteType
siteType listAnswer ty = SiteType rendered
  (modulesOfType ty) (nominalHeadsOfType ty)
  where
    base = renderType ty
    rendered = T.pack (if listAnswer then "[" ++ base ++ "]" else base)

renderType :: Type -> String
renderType = renderWithContext stableContext . ppr
  where
    stableContext = defaultSDocContext { sdocSuppressUniques = True }

-- | The declaration text for a reply type's 'TyCon', for a model constructing
-- that reply value. Stripped of 'GHC.Iface.Type' representation pragmas
-- (@{-# UNPACK #-}@ and the strictness bang it always wraps): those describe
-- runtime layout, not the surface syntax a model would write. Whether this
-- text is worth showing at all (a workspace/session type) versus a library
-- type already named by "reply type X" is decided by the caller, which knows
-- the compiled workspace's own modules; this stays a pure rendering of the
-- 'TyCon' alone.
replyDeclaration :: Type -> Maybe T.Text
replyDeclaration ty = case splitTyConApp_maybe ty of
  Nothing -> Nothing
  Just (constructor, _) -> Just (stripRepresentationPragmas (T.pack (renderWithContext defaultSDocContext
    (pprTyThingInContext (ShowSub ShowIface ShowForAllWhen) (ATyCon constructor)))))

stripRepresentationPragmas :: T.Text -> T.Text
stripRepresentationPragmas =
  T.replace "{-# UNPACK #-} !" "" . T.replace "{-# UNPACK #-}!" "" .
  T.replace "{-# UNPACK #-} " "" . T.replace "{-# UNPACK #-}" ""

buildYieldSite :: Word64 -> VerbSpec -> T.Text -> Word64 -> Type -> [Type] -> YieldSite
buildYieldSite identity spec origin ordinal answer inputs =
  let answerSite = siteType (vsListAnswer spec) answer
      inputSites = map (siteType False) inputs
  in YieldSite identity origin ordinal answerSite inputSites (replicate (length inputSites) Nothing)
      (replyDeclaration answer) Nothing

siteIdentity :: IdentityResolver -> TypeGraph -> VerbSpec -> SiteBinder -> Word64
  -> TypeNodeId -> [TypeNodeId] -> Either TypeSyntaxIdentityError Word64
siteIdentity resolver graph spec origin ordinal wire inputs = do
  syntax <- encodeTypeSyntaxIdentity resolver graph (wire : inputs)
  let array fields = CBOR.encodeListLen (fromIntegral (length fields)) <> fold fields
      domain = case origin of
        DeclaredBinder{} -> 0
        PrivateBinder{} -> 1
      binder = array [CBOR.encodeWord domain, encodeSymbol (siteSymbol origin)]
      delivery = case vsDelivery spec of
        DeliverHostAnswer -> 0
        DeliverLiveReentry -> 1
        DeliverExitCellFill -> 2
        DeliverTerminalCapture -> 3
      payload = toStrictByteString (array
        [ CBOR.encodeString "tidepool-typed-site/v3", binder
        , CBOR.encodeWord64 ordinal, CBOR.encodeString (T.pack (verbKey spec))
        , CBOR.encodeWord delivery, CBOR.encodeBytes syntax ])
      hashed = BS.foldl' (\acc byte -> (acc `shiftL` 8) .|. fromIntegral byte) 0
        (BS.take 8 (SHA256.hash payload))
  pure (hashed .&. 0x7fffffffffffffff)

-- | The saturated final lifted result index is an intrinsic constructor fact.
-- Unresolved indices remain explicit unconstructible nodes in the type graph.
requestReplyIndex :: DataCon -> Maybe Type
requestReplyIndex constructor = case splitTyConApp_maybe (dataConOrigResTy constructor) of
  Just (family, arguments)
    | length arguments == tyConArity family
    , index : _ <- reverse arguments
    , isLiftedTypeKind (typeKind index) -> Just index
  _ -> Nothing
