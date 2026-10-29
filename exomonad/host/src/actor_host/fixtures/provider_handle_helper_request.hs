{-# LANGUAGE TypeApplications #-}
import Tidepool.Actors.Exomonad
import qualified Persona.Spec as Persona

providerHandleValue <- pure (41 :: Int)
Right handleReviewer <- spawnSubagent (FreshCtx "Return the requested review through the typed request. Do not run commands or edit memory.") SameDir
  ((defaultSpawnOptions currentModel (Persona.helperSpec @Persona.HelperEffects))
    { spawnLabel = Just "provider-handle-review" })
Right handleReview <- request @Text handleReviewer
  ("Return review-ready when the provider test releases you." :: Text) defaultRequestOptions
display True
