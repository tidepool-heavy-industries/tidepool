module ActivationDisplayOriginal (Task, make, score) where

import qualified Data.Text as Text
import Tidepool.Inspection.Display (Display (..), WorkbenchDisplay (..))

newtype Task = Task Int

-- Keep both edges visible at the module boundary. The producer uses step,
-- the preview uses step and score, and the following cell uses only score.
{-# NOINLINE step #-}
step :: Int -> Int
step n = n + 3

{-# NOINLINE score #-}
score :: Int -> Int
score n = n * 2

make :: Int -> Task
make n = Task (step n)

instance Display Task where
  displayWith budget (Task n) =
    let text = Text.pack (show (score (step n)))
    in (Text.take budget text, Text.length text > budget)

instance WorkbenchDisplay Task where
  workbenchDisplay = displayWith 65536
  workbenchActivationDisplay = displayWith
