state <- pollResponse forwarded
released <- forgetResponse forwarded
let answer = case state of { ResponseReady r -> responseValue r; _ -> 0 }
display (released == ResponseForgotten && answer == 91)
