{-# LANGUAGE DataKinds #-}
{-# LANGUAGE OverloadedStrings #-}
module Project.AssertionCoverage where

import Control.Monad.Freer (Eff)
import Tidepool.Check

empty, generic, counted, failed :: Eff '[RecipeCheck] ()
empty = pure ()
generic = assertThat "generic assertion is not counted" True
counted = check "first counted assertion" True >> check "second counted assertion" True
failed = check "original failed assertion" False
