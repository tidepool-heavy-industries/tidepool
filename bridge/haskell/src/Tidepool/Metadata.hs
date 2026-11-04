module Tidepool.Metadata
  ( DCMeta(..)
  , MetadataConflict(..), metadataForConstructors
  , BindingFacts, bindingGroupCount, bindingHasIO, bindingHasName
  , captureBindingFacts, captureSourceBindingFacts, mergeBindingFacts
  , captureBindingModuleReferences
  , wiredInDataCons
  ) where

import Control.Monad (foldM)
import Control.DeepSeq (deepseq)
import Data.List (foldl')
import Data.Text (Text)
import qualified Data.Text as T
import Data.Word (Word64)
import qualified Data.Map.Strict as Map
import qualified Data.Set as Set
import GHC.Builtin.Names (ioTyConKey)
import GHC.Builtin.Types
  ( charDataCon, consDataCon, doubleDataCon, falseDataCon, floatDataCon
  , intDataCon, nilDataCon
  , trueDataCon, tupleDataCon, unitDataCon, wordDataCon )
import GHC.Core (Bind(..), CoreBind, CoreExpr, Expr(..), Alt(..))
import GHC.Core.DataCon
  ( DataCon, dataConFieldLabels, dataConName, dataConOrigArgTys
  , dataConRepArgTys, dataConSrcBangs, dataConTag, dataConTyCon
  , isVanillaDataCon )
import GHC.Core.Predicate (isCoVarType)
import GHC.Core.TyCo.Rep (Scaled(..))
import GHC.Core.TyCo.Tidy (tidyOpenType)
import GHC.Core.TyCon (tyConUnique)
import GHC.Core.Type (Type, splitFunTy_maybe, splitTyConApp_maybe)
import GHC.Data.FastString (unpackFS)
import GHC (HsBang(..), HsSrcBang(..), SrcStrictness(..), SrcUnpackedness(..))
import GHC.Types.FieldLabel (flLabel)
import GHC.Types.Id (Id, idName, idType)
import GHC.Types.Name (nameOccName, isExternalName, nameModule_maybe)
import GHC.Unit.Types (Module)
import GHC.Types.Name.Occurrence (occNameString)
import GHC.Types.Unique (getKey)
import GHC.Types.Var.Env (emptyTidyEnv)
import GHC.Utils.Outputable
  (SDoc, defaultSDocContext, ppr, renderWithContext, sdocSuppressUniques)
import Language.Haskell.Syntax.Basic (Boxity(..), FieldLabelString(..))

import Tidepool.ConstructorIdentity (IssuedConstructor, issuedDataCon, issuedConstructorIdentity, issuedConstructorHostId, wiredInConstructor, TypeIdentityFailure)
import Tidepool.Identity (qualifiedName)
import Tidepool.ExecutionSchema (ConstructorIdentity(..))

data DCMeta = DCMeta
  { dcmIdentity    :: !ConstructorIdentity
  , dcmId          :: !Word64
  , dcmName        :: !Text
  , dcmTag         :: !Int
  , dcmArity       :: !Int
  , dcmBangs       :: ![Text]
  , dcmQualName    :: !Text
  , dcmFieldLabels :: ![Text]
  , dcmTypeName    :: !Text
  , dcmFieldTypes  :: ![Text]
  } deriving (Eq, Show)

data MetadataConflict
  = MetadataNominalConflict Word64 ConstructorIdentity ConstructorIdentity
  | MetadataMissingOwner Word64 Text
  | MetadataIdentityIssuanceFailure TypeIdentityFailure
  | MetadataFieldConflict DCMeta DCMeta
  deriving (Eq, Show)

dcToMeta :: IssuedConstructor -> Either MetadataConflict DCMeta
dcToMeta issued = do
  let dc = issuedDataCon issued
  pure DCMeta
   { dcmIdentity = issuedConstructorIdentity issued
   , dcmId = issuedConstructorHostId issued
  , dcmName = T.pack (occNameString (nameOccName (dataConName dc)))
  , dcmTag = dataConTag dc
  , dcmArity = valueRepArity dc
  , dcmBangs = map mapBang (dataConSrcBangs dc)
  , dcmQualName = qualifiedName (dataConName dc)
  , dcmFieldLabels = map (T.pack . unpackFS . field_label . flLabel) (dataConFieldLabels dc)
  , dcmTypeName = renderMetaType (ppr (dataConTyCon dc))
  , dcmFieldTypes = if isVanillaDataCon dc
      then [renderFieldType ft | Scaled _ ft <- dataConOrigArgTys dc]
      else []
  }

-- | Render an 'SDoc' the way every @meta.cbor@ text field is rendered — the
-- sole point that text reaches 'DCMeta', so this context covers every field.
--
-- Field types (and, defensively, the type name) can carry compiler-generated
-- (kind-inference, or interface-reloaded) type/kind variables. Those
-- variables have GHC's \"System\" name sort, and GHC's default printer
-- (@'GHC.Types.Name.pprSystem'@) shows a System name as its 'OccName' plus
-- @_@ plus its raw 'Unique' UNCONDITIONALLY — unlike an ordinary name, this
-- is not gated on debug/dump style, so 'tidyOpenType' alone cannot suppress
-- it (tidying only reassigns 'OccName's to avoid a same-name clash; it does
-- not change a name's sort, and the unique suffix is added at print time
-- regardless of the tidied 'OccName'). Confirmed empirically: a synthetic
-- System-named tyvar renders with its unique both before and after
-- 'tidyOpenType', and stops only once 'sdocSuppressUniques' is set.
--
-- A long-running worker's 'Unique' supply has advanced by however many prior
-- compiles it has served, so an unsuppressed unique leaks worker history
-- into 'meta.cbor', breaking byte-determinism (and the content-addressed
-- compile cache) across otherwise-identical compiles. 'sdocSuppressUniques'
-- removes that leak; 'tidyOpenType' (applied at the one call site that needs
-- it, 'renderFieldType') still does its own job of giving two distinct free
-- variables distinct display names so suppressing uniques never makes
-- genuinely different variables print identically.
renderMetaType :: SDoc -> Text
renderMetaType = T.pack . renderWithContext (defaultSDocContext { sdocSuppressUniques = True })

-- | Render a field type for 'dcmFieldTypes'. 'tidyOpenType' assigns a fresh,
-- structurally-determined display name (a, b, c, ...) to every free
-- type/kind variable, starting from 'emptyTidyEnv', so distinct variables
-- never collide once 'renderMetaType' hides their uniques; see
-- 'renderMetaType' for why that hiding is the part that actually closes the
-- worker-history leak.
renderFieldType :: Type -> Text
renderFieldType ft = renderMetaType (ppr (tidyOpenType emptyTidyEnv ft))

-- Metadata is issued from the same compiler constructors as executable
-- projection. Distinct nominal owners or conflicting rows never overwrite one
-- another, even when their runtime id or public qualified spelling collides.
metadataForConstructors :: [IssuedConstructor] -> Either MetadataConflict [DCMeta]
metadataForConstructors native = do
  wired <- traverse (either (Left . MetadataIdentityIssuanceFailure) Right . wiredInConstructor) wiredInConstructors
  Map.elems <$> foldM step Map.empty (wired ++ native)
 where
  step known dc = do
    row <- dcToMeta dc
    case Map.lookup (dcmId row) known of
      Just old | dcmIdentity old /= dcmIdentity row ->
        Left (MetadataNominalConflict (dcmId row) (dcmIdentity old) (dcmIdentity row))
      Just old | old /= row -> Left (MetadataFieldConflict old row)
      _ -> Right (Map.insert (dcmId row) row known)

-- Completed observations contain no Core, Ids, Types or deferred GHC lookups.
-- Counts describe binding groups; duplicate names retain their first occurrence.
data BindingFacts = BindingFacts !Int !(Map.Map Text Bool)
  deriving (Eq, Show)

bindingGroupCount :: BindingFacts -> Int
bindingGroupCount (BindingFacts count _) = count

bindingHasIO :: BindingFacts -> String -> Bool
bindingHasIO (BindingFacts _ names) name = Map.findWithDefault False (T.pack name) names

bindingHasName :: BindingFacts -> String -> Bool
bindingHasName (BindingFacts _ names) name = Map.member (T.pack name) names

captureBindingFacts :: [CoreBind] -> BindingFacts
captureBindingFacts = captureNamedBindingFacts (\_ identifier -> occurrence identifier)

-- Fresh outputs historically externalized internal top binders by their ordinal
-- across all groups. Metadata needs that name, not a rewritten expression graph.
captureSourceBindingFacts :: [CoreBind] -> BindingFacts
captureSourceBindingFacts = captureNamedBindingFacts $ \ordinal identifier ->
  occurrence identifier ++ if isExternalName (idName identifier)
    then "" else "_t" ++ show ordinal

occurrence :: Id -> String
occurrence identifier = occNameString (nameOccName (idName identifier))

captureNamedBindingFacts :: (Int -> Id -> String) -> [CoreBind] -> BindingFacts
captureNamedBindingFacts nameFor binds =
  let count = length binds
      names = Map.fromListWith (\_ first -> first)
        [(T.pack (nameFor ordinal identifier), hasIOType (idType identifier))
        | (ordinal, identifier) <- zip [0 :: Int ..] (concatMap binders binds)]
  in count `seq` names `deepseq` BindingFacts count names
  where
    binders (NonRec b _) = [b]
    binders (Rec pairs) = map fst pairs

mergeBindingFacts :: [BindingFacts] -> BindingFacts
mergeBindingFacts = foldl' combine (BindingFacts 0 Map.empty)
  where
    combine (BindingFacts count names) (BindingFacts next more) =
      BindingFacts (count + next) (Map.union names more)

hasIOType :: Type -> Bool
hasIOType ty = case splitTyConApp_maybe ty of
  Just (tc, _) | getKey (tyConUnique tc) == getKey ioTyConKey -> True
  _ -> maybe False (\(_, _, _, result) -> hasIOType result) (splitFunTy_maybe ty)

-- | Defining modules of actual RHS variable occurrences. Detach the complete
-- immutable set at capture WHNF; binder types, unfoldings, coercions and type
-- expressions are intentionally outside this observation.
captureBindingModuleReferences :: [CoreBind] -> Set.Set Module
captureBindingModuleReferences bindings =
  let references = Set.unions (map rhsModules bindings)
  in references `deepseq` references
  where
    rhsModules (NonRec _ rhs) = externalVarModules rhs
    rhsModules (Rec ps)       = Set.unions [ externalVarModules rhs | (_, rhs) <- ps ]

-- | Every defining module referenced by a real 'Var'
-- occurrence anywhere in a Core expression, at any binding depth. No
-- bound-variable tracking needed, unlike 'Translate.exprFreeVarKeys': a Core
-- 'Var' occurrence already points at its exact binder 'Id' (resolved by the
-- renamer/typechecker), so a local binder can never be confused with an
-- unrelated same-named import the way source text could — this walk cannot
-- under- OR over-count due to shadowing. Over-inclusion elsewhere (e.g. a
-- 'Var' for a DataCon worker, whose own defining module needs no -O2
-- unfoldings to be useful — its representation comes from static DataCon
-- info, always available regardless of tier) is harmless: the only failure
-- mode this item must avoid is EXCLUDING a module the target's Core
-- genuinely needs; including one too many only gives back some of the tier's
-- win, never correctness.
externalVarModules :: CoreExpr -> Set.Set Module
externalVarModules = go
  where
    go expr = case expr of
      Var v -> case nameModule_maybe (idName v) of
        Just m -> Set.singleton m
        _ -> Set.empty
      Lit _           -> Set.empty
      App f a         -> go f `Set.union` go a
      Lam _ e         -> go e
      Let b e         -> bindRefs b `Set.union` go e
      Case s _ _ alts -> go s `Set.union` Set.unions [ go rhs | Alt _ _ rhs <- alts ]
      Cast e _        -> go e
      Tick _ e        -> go e
      Type _          -> Set.empty
      Coercion _      -> Set.empty
    bindRefs (NonRec _ rhs) = go rhs
    bindRefs (Rec ps)       = Set.unions [ go rhs | (_, rhs) <- ps ]

wiredInDataCons :: Either MetadataConflict [DCMeta]
wiredInDataCons = traverse (\dc -> either (Left . MetadataIdentityIssuanceFailure) dcToMeta (wiredInConstructor dc)) wiredInConstructors

wiredInConstructors :: [DataCon]
wiredInConstructors =
  [ consDataCon, nilDataCon, trueDataCon, falseDataCon, charDataCon, unitDataCon
  , intDataCon, wordDataCon, doubleDataCon, floatDataCon
  ] ++ map (tupleDataCon Boxed) [2 .. 5]


valueRepArity :: DataCon -> Int
valueRepArity dc = length
  [ () | Scaled _ ty <- dataConRepArgTys dc, not (isCoVarType ty) ]

mapBang :: HsSrcBang -> Text
mapBang (HsSrcBang _ (HsBang srcUnpack srcBang)) = case (srcUnpack, srcBang) of
  (_, SrcStrict) -> "SrcBang"
  (SrcUnpack, _) -> "SrcUnpack"
  _ -> "NoSrcBang"
