-- | Compiler-owned prepared representation. Structural projection tests may
-- inspect malformed IR here; this data issues no source or execution admission.
module Tidepool.PreparedStg.Internal
  ( PreparedModule(..), PreparedCoverage(..), BindingRoster(..), PreparedEntryContext(..)
  , FatPreparationUnit(..), HomeCoordinates(..)
  , PackageGroupDonor(..), PackageAuthorities(..), PackageSymbolUse(..)
  ) where

import Data.Map.Strict (Map)
import Data.Set (Set)
import Data.Text (Text)
import Data.Word (Word32, Word64)
import GHC.Core.TyCon (TyCon)
import GHC.Stg.Pipeline (StgCgInfos)
import GHC.Stg.Syntax (CgStgTopBinding)
import GHC.Types.Name (Name)
import GHC.Types.Var (Id)
import GHC.Types.Var.Set (IdSet)
import GHC.Unit.Types (Module, Unit)
import Tidepool.ConstructorIdentity (IdentityResolver, IssuedConstructor)
import Tidepool.ExecutionEncode (ProjectedGroupEncoding)
import Tidepool.ExecutionSchema (SymbolIdentity)
import Tidepool.PreparedFormatting (FormattingAuthority)
import Tidepool.PreparedTime (TimeAuthority)
import Tidepool.FatIface (OwnerInterfaceContext)
import Tidepool.FinalizedModule (FinalizedModule)
import Tidepool.EffectSchema (YieldSite)
import Tidepool.PreparedSites (PreparedSite, SiteRejection, PreparedSiteDependencies)
import Tidepool.TypePolicy (TypeGraph)

-- Only a completed pure package unit can retain one of these projections.
-- The unit owns the exact resolver and STG. The consuming target owns all
-- occurrence indices, selected roots and interface obligations.
data PackageGroupDonor = PackageGroupDonor !PackageAuthorities ![PackageSymbolUse]
  !ProjectedGroupEncoding ![IssuedConstructor]

data PackageAuthorities = PackageAuthorities !(Maybe FormattingAuthority)
  !(Maybe TimeAuthority) !(Maybe (Module, Unit, Module)) !(Maybe Unit)
  deriving stock (Eq)

-- Resolution distinguishes an unassigned Name from an assigned symbol even
-- if the raw external spelling is identical.
data PackageSymbolUse = PackageSymbolUse !Name !SymbolIdentity !(Maybe SymbolIdentity)

-- An anchor is the first Core group in a private component, before selection.
data FatPreparationUnit = OriginalComponent !Int | ConstructorWorkers
  deriving (Eq, Ord, Show)

-- Numbering spans the defining Core, including groups omitted from the request.
data HomeCoordinates = HomeCoordinates !FatPreparationUnit !Word64
  deriving (Eq, Show)

-- | Missing same-owner tops are defects in complete source. In a component
-- they remain explicit globals for demand discovery at the original owner.
data PreparedCoverage = CompleteSourceModule | ExactBodySubset | HomeComponent !HomeCoordinates
  deriving (Eq, Show)

-- A complete HOME roster retains the coordinates of its constituent units.
-- A view keeps its original coordinates but cannot certify coverage.
data BindingRoster = OriginalRoster | CompleteHomeRoster ![Word32] | BindingView [Word32] deriving (Eq)

-- Direct typed Core adapters may carry provisional entries. Canonical units
-- retain their exact declaring owner; assembly never accepts provisional maps.
data PreparedEntryContext
  = ProvisionalEntries (Map Name Id)
  | DeclaringEntries OwnerInterfaceContext
  | HomeEntries !FinalizedModule

-- | Prepared output and projection evidence for one defining module.
data PreparedModule = PreparedModule
  { preparedModule :: Module
  , preparedIdentityResolver :: IdentityResolver
  , preparedCoverage :: PreparedCoverage
  , preparedRoster :: !BindingRoster
  , preparedBindings :: [(CgStgTopBinding, IdSet)]
  -- | Exact top Names before CorePrep can introduce floated bindings.
  , preparedOriginalTopNames :: Set Name
  -- | Component spellings issued against the unfiltered defining Core.
  , preparedStableTopSpellings :: Map Name Text
  , preparedTagSigs :: StgCgInfos
  -- | Defining-module sibling Ids only, replayed after memo validity checks.
  , preparedSitedSiblings :: Map String Id
  , preparedYieldSites :: [YieldSite]
  , preparedPreparedSites :: [PreparedSite]
  , preparedTypeGraph :: TypeGraph
  -- | Typed sites that failed elaboration, raised only if projection
  -- reaches their top binder.
  , preparedSiteRejections :: [SiteRejection]
  , preparedRequestSiteTyCon :: Maybe TyCon
  , preparedAuthorityDependent :: Bool
  , preparedSiteDependencies :: Maybe PreparedSiteDependencies
  , preparedIntrinsicNames :: Set Name
  -- | Exact declaring Ids, separate from provisional STG shapes.
  , preparedExpectedEntries :: PreparedEntryContext
  }
