module Tidepool.FamilyConsistency
  ( FamilyConsistencyRejection(..), renderFamilyConsistencyRejection
  , validateCompilationFamilies, validateEnvironmentFamilies
  ) where

import Control.Exception (Exception, throwIO)
import GHC.Driver.Env (HscEnv, hsc_HPT)
import GHC.Tc.Types (TcGblEnv(..), ImportAvails(..))
import GHC.Core.FamInstEnv (FamInst)
import GHC.Unit.Module (Module)
import GHC.Unit.Home.ModInfo (HomeModInfo(..), eltsHpt)
import GHC.Unit.Module.ModDetails (md_fam_insts)
import Tidepool.DeclarationJoin (JoinDecision(..), JoinRejection, validateFamilyClosure)

-- A retained equation conflict is a source refusal, independent of which
-- frontend or worker boundary performs the consistency check.
data FamilyConsistencyRejection = FamilyConsistencyRejection JoinRejection String
  deriving Show
instance Exception FamilyConsistencyRejection

renderFamilyConsistencyRejection :: FamilyConsistencyRejection -> String
renderFamilyConsistencyRejection (FamilyConsistencyRejection reason diagnostic) =
  "retained family consistency refused compilation (" ++ show reason ++ "): " ++ diagnostic

-- Hidden original owners remain consistency inputs even when their lexical
-- instances are excluded from lookup. Every fresh frontend checks local
-- equations against that complete retained closure, including its packages.
validateCompilationFamilies :: HscEnv -> TcGblEnv -> IO ()
validateCompilationFamilies environment local =
  validateFamilies environment (imp_finsts (tcg_imports local)) (tcg_fam_insts local)

-- Successful source-load interfaces and exact hidden originals coexist only
-- after hydration. Check their equations before reusing any loaded metadata.
validateEnvironmentFamilies :: HscEnv -> IO ()
validateEnvironmentFamilies environment = validateFamilies environment [] []

validateFamilies :: HscEnv -> [Module] -> [FamInst] -> IO ()
validateFamilies environment imports local = do
  let homes = eltsHpt (hsc_HPT environment)
      retained = concatMap (md_fam_insts . hm_details) homes ++ local
  decision <- validateFamilyClosure environment imports retained
  case decision of
    JoinAccepted -> pure ()
    JoinRejected reason diagnostic -> throwIO (FamilyConsistencyRejection reason diagnostic)
